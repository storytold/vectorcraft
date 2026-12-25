//! ScriptUI dialogs (`new Window("dialog")`, [`vectorcraft_js::scriptui`]): the description a run
//! gives when it shows one, checked and laid out here before the app draws it, and the events the
//! person or `script.run`'s `answers` give back. A palette (`new Window("palette")`) is described
//! and laid out the same way; [`super::palettes`] keeps it and its events, and the host functions
//! `palette`, `paletteShow`, `paletteUpdate`, `paletteHide`, `paletteClose` and `paletteEvent` here
//! act for a run in a named engine, and throw [`PALETTE_NEEDS_ENGINE`] in any other.
//!
//! A description lists the dialog first and each control after the container that holds it. It is
//! refused with an error thrown at `show()` when a control's container comes after it or is not a
//! group or panel, when it holds more than [`MAX_CONTROLS`] controls, nests deeper than
//! [`MAX_DEPTH`], has more than [`MAX_ITEMS`] list items or a text longer than [`MAX_TEXT_BYTES`],
//! names an orientation or an alignment that does not exist, or gives a slider a minimum above its
//! maximum. Sizes, places, spacing and margins are clamped to [`MAX_EXTENT`] pixels, and a slider's
//! or progress bar's value to its range.
//!
//! The layout follows each container's `orientation` (row, column or stack), `alignChildren`,
//! `spacing` and `margins`, a control's `alignment`, `preferredSize` (or `size`), `minimumSize`,
//! `maximumSize` and `bounds` (left, top, right and bottom in its container); a width or height of
//! 0 or less in a size leaves that side to the layout. A control's size comes from its text, items and kind, by
//! VectorCraft's own estimates of a 7-pixel character and a 16-pixel line. The layout is worked out
//! with loops over the list, from the last control to the first for sizes and from the first to the
//! last for places, so a description's nesting takes no native stack.
//!
//! A control's `graphics` part gives its brushes and pens (a solid color, or a theme color), its
//! font, and what its `onDraw` drew ([`vectorcraft_js::scriptui`]). A static text's size estimate
//! follows its font's size. Once the dialog is laid out, each drawn path becomes its figures, a
//! rectangle or ellipse without a width or height reaching to the control's edge and an ellipse
//! drawn with [`ELLIPSE_POINTS`] points, and a filled path becomes the pieces that cover it by the
//! nonzero rule. Filling a dialog's paths may take at most [`MAX_FILL_WORK`] edge visits; a dialog
//! whose crossing paths need more is refused with a `RangeError`. Each different error an
//! `onDraw` throws, and a note for each element other than a static text whose `graphics` sets a
//! text color or a font, goes once to the run's console, and the report's record of the dialog
//! lists up to [`MAX_DRAW_ERRORS`] of them in `drawErrors`.
//!
//! A run with nobody to ask takes one answer from `answers` for each `show()`: `{kind: "window",
//! value: [step, ...]}`, where a step is `{control, event: "click"}`, `{control, event: "change",
//! value}` or `{event: "close"}`. `control` is a control's `name`, or else its text; `value` is an
//! edit field's text, a slider's number, or a list's item index or `null`. Each time the dialog
//! waits it takes the next step; a dialog that waits with no step left, a step for a control the
//! dialog does not hold or cannot take it, and steps left when the dialog closes end the run.
//!
//! The limits here are VectorCraft's own: [`MAX_EXTENT`], and the js crate's [`MAX_CONTROLS`],
//! [`MAX_DEPTH`], [`MAX_ITEMS`] and [`MAX_TEXT_BYTES`].

use std::rc::Rc;

use serde_json::{Map, Value, json};
use vectorcraft_js::{Data, HostError, HostItem, Realm, RunError};

pub use vectorcraft_js::scriptui::{
    DEFAULT_FONT_SIZE, ELLIPSE_POINTS, MAX_CONTROLS, MAX_DEPTH, MAX_DRAW_OPS, MAX_DRAW_POINTS, MAX_FONT_SIZE, MAX_ITEMS, MAX_PATH_POINTS,
    MAX_TEXT_BYTES,
};

use super::Host;
use super::palettes::Queued;

/// The largest size or place, in pixels, of a dialog or a control in it.
pub const MAX_EXTENT: f32 = 8192.0;
/// A character's width and a line's height in VectorCraft's size estimates, in pixels.
const CHAR: f32 = 7.0;
const LINE: f32 = 16.0;

/// A dialog's element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiKind {
    Dialog,
    Group,
    Panel,
    StaticText,
    EditText,
    Button,
    CheckBox,
    RadioButton,
    DropDownList,
    ListBox,
    Slider,
    ProgressBar,
}

impl UiKind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "dialog" => Self::Dialog,
            "group" => Self::Group,
            "panel" => Self::Panel,
            "statictext" => Self::StaticText,
            "edittext" => Self::EditText,
            "button" => Self::Button,
            "checkbox" => Self::CheckBox,
            "radiobutton" => Self::RadioButton,
            "dropdownlist" => Self::DropDownList,
            "listbox" => Self::ListBox,
            "slider" => Self::Slider,
            "progressbar" => Self::ProgressBar,
            _ => return None,
        })
    }

    /// Does it hold controls?
    pub fn container(self) -> bool {
        matches!(self, Self::Dialog | Self::Group | Self::Panel)
    }

    /// Does a click reach it?
    pub fn clicks(self) -> bool {
        matches!(self, Self::Button | Self::CheckBox | Self::RadioButton)
    }
}

/// How a container places its controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Row,
    Column,
    Stack,
}

/// Where a control goes across its container: left or top, right or bottom, the middle, or the
/// whole width or height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
    Center,
    Fill,
}

/// A control's place and size in the dialog, from its top left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A color a brush or pen paints with: red, green, blue and opacity from 0 to 1, or a theme color,
/// which paints with the dialog's own background color (a brush) or text color (a pen).
#[derive(Clone, Debug, PartialEq)]
pub enum UiPaint {
    Solid([f32; 4]),
    Theme(String),
}

/// A font of a control's `graphics` object or of a drawn string.
#[derive(Clone, Debug, PartialEq)]
pub struct UiFont {
    pub name: String,
    pub bold: bool,
    pub italic: bool,
    /// The size in points.
    pub size: f32,
}

impl Default for UiFont {
    fn default() -> Self {
        UiFont { name: "dialog".into(), bold: false, italic: false, size: DEFAULT_FONT_SIZE as f32 }
    }
}

/// A point in a control, in pixels from its top left corner.
pub type UiPoint = [f32; 2];

/// One thing an `onDraw` drew, in pixels from its control's top left corner.
#[derive(Clone, Debug, PartialEq)]
pub enum UiShape {
    /// A filled path, as the pieces that cover it: convex polygons that meet edge to edge.
    Fill { paint: UiPaint, pieces: Vec<Vec<UiPoint>> },
    /// A stroked path, as its figures, each with whether it is closed.
    Stroke { paint: UiPaint, width: f32, figures: Vec<(Vec<UiPoint>, bool)> },
    /// A string whose top left corner is at `at`.
    Text { paint: UiPaint, text: String, at: UiPoint, font: UiFont },
}

/// What a control's `onDraw` drew.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiDrawing {
    pub shapes: Vec<UiShape>,
    /// How many shapes go under the control's own look, which `drawOSControl()` drew after them;
    /// `None` when it was not called and the control shows only the drawing.
    pub control_at: Option<usize>,
    /// The error the `onDraw` threw; the control then has its own look and no drawing.
    pub error: Option<String>,
    /// The drawing as the description gave it, made into `shapes` once the dialog is laid out.
    ops: Vec<DrawOp>,
}

/// The colors, font and drawing of a control's `graphics` object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiGraphics {
    pub background: Option<UiPaint>,
    pub foreground: Option<UiPaint>,
    pub disabled_background: Option<UiPaint>,
    pub disabled_foreground: Option<UiPaint>,
    pub font: UiFont,
    pub drawing: Option<UiDrawing>,
}

impl UiGraphics {
    /// The background a control fills its place with, enabled or not.
    pub fn background(&self, enabled: bool) -> Option<&UiPaint> {
        if enabled { self.background.as_ref() } else { self.disabled_background.as_ref().or(self.background.as_ref()) }
    }

    /// The color a control's text takes, enabled or not.
    pub fn foreground(&self, enabled: bool) -> Option<&UiPaint> {
        if enabled { self.foreground.as_ref() } else { self.disabled_foreground.as_ref().or(self.foreground.as_ref()) }
    }

    /// Does the control show its own look: with no `onDraw`, one that called `drawOSControl()`,
    /// or one that threw?
    pub fn shows_control(&self) -> bool {
        self.drawing.as_ref().is_none_or(|d| d.control_at.is_some() || d.error.is_some())
    }
}

/// One part of a drawn path; a side of a rectangle or ellipse that is `None` reaches to the
/// control's edge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PathPart {
    Move(f64, f64),
    Line(f64, f64),
    Rect(f64, f64, Option<f64>, Option<f64>),
    Ellipse(f64, f64, Option<f64>, Option<f64>),
    Close,
}

/// A drawing operation as the description gives it.
#[derive(Clone, Debug, PartialEq)]
enum DrawOp {
    Fill(UiPaint, Vec<PathPart>),
    Stroke(UiPaint, f32, Vec<PathPart>),
    Text(UiPaint, String, UiPoint, UiFont),
}

/// One element of a [`ScriptUiDialog`].
#[derive(Clone, Debug, PartialEq)]
pub struct UiNode {
    pub kind: UiKind,
    /// A number no other element of the run has, which stays with the element while the script
    /// adds and removes controls; its index in the description when the description gives none.
    pub id: u64,
    /// The index of its container; the dialog's own is 0.
    pub parent: usize,
    pub name: String,
    pub text: String,
    /// It and every container around it are enabled.
    pub enabled: bool,
    /// It and every container around it are visible.
    pub visible: bool,
    /// A check box's or radio button's value.
    pub checked: bool,
    /// A slider's or progress bar's value, within `min` to `max`.
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub items: Vec<String>,
    /// How many times the script replaced a list's items (removed or added some), which tells a
    /// list from one that holds the same texts again.
    pub items_revision: u64,
    pub selection: Option<usize>,
    /// How many times a list's items were added or removed, which a palette's waiting change of
    /// the list is checked against.
    pub revision: f64,
    pub multiline: bool,
    pub readonly: bool,
    pub rect: UiRect,
    /// Its `graphics` object's colors and font and what its `onDraw` drew; `None` when the script
    /// set none of them.
    pub graphics: Option<Box<UiGraphics>>,
    orientation: Orientation,
    align_children: (Option<Align>, Option<Align>),
    alignment: (Option<Align>, Option<Align>),
    spacing: f32,
    margins: [f32; 4],
    size: [Option<f32>; 2],
    min_size: [Option<f32>; 2],
    max_size: [Option<f32>; 2],
    bounds: Option<UiRect>,
    /// The characters an edit field or static text reserves room for in its width.
    characters: Option<f32>,
}

impl UiNode {
    /// How much of a progress bar is done, from 0 to 1.
    pub fn fraction(&self) -> f32 {
        if self.max <= self.min || self.value <= self.min {
            return 0.0;
        }
        if self.value >= self.max {
            return 1.0;
        }
        let span = self.max - self.min;
        // A range wider than the largest number is measured at half scale.
        let part =
            if span.is_finite() { (self.value - self.min) / span } else { (self.value / 2.0 - self.min / 2.0) / (self.max / 2.0 - self.min / 2.0) };
        part.clamp(0.0, 1.0) as f32
    }
}

/// A dialog a run shows, checked and laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptUiDialog {
    /// The dialog first, then each control after the container that holds it.
    pub nodes: Vec<UiNode>,
    /// The button Enter clicks and the one Escape clicks.
    pub default_element: Option<usize>,
    pub cancel_element: Option<usize>,
    /// Which `show()` of the run this is, counted from 1; 0 before it shows.
    pub shown: u64,
}

impl ScriptUiDialog {
    /// The dialog's title.
    pub fn title(&self) -> &str {
        self.nodes.first().map_or("", |n| n.text.as_str())
    }

    /// The size of the dialog's content.
    pub fn size(&self) -> (f32, f32) {
        self.nodes.first().map_or((0.0, 0.0), |n| (n.rect.w, n.rect.h))
    }

    /// The first control whose name is `control`, or else the first control without a name
    /// whose text is `control`.
    pub fn find(&self, control: &str) -> Option<usize> {
        let by = |name: bool| {
            let hit = |n: &UiNode| if name { !control.is_empty() && n.name == control } else { n.name.is_empty() && n.text == control };
            self.nodes.iter().enumerate().skip(1).find(|(_, n)| hit(n)).map(|(i, _)| i)
        };
        by(true).or_else(|| by(false))
    }

    /// The index in [`Self::nodes`] of the control whose id ([`UiNode::id`]) is `id`, if the dialog
    /// has one.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id).filter(|i| *i > 0)
    }

    /// Shows in the control of `event` the value the script reads once it has the event, before its
    /// handlers run: a change's value, a check box turned over, or a radio button on and the ones
    /// next to it in its container off. An event the dialog cannot take ([`check_event`]) shows
    /// nothing.
    pub fn show_event(&mut self, event: &UiEvent) {
        match check_event(self, event.clone()) {
            Ok(UiEvent::Change(i, value)) => {
                if let Some(n) = self.nodes.get_mut(i) {
                    match value {
                        UiValue::Text(t) => n.text = t,
                        UiValue::Number(v) => n.value = v,
                        UiValue::Index(k) => n.selection = k,
                    }
                }
            }
            Ok(UiEvent::Click(i)) => match self.nodes.get(i).map(|n| (n.kind, n.parent)) {
                Some((UiKind::CheckBox, _)) => self.nodes[i].checked = !self.nodes[i].checked,
                Some((UiKind::RadioButton, parent)) => {
                    let next_to = |k: &usize| self.nodes[*k].parent == parent;
                    let radio = |k: &usize| self.nodes[*k].kind == UiKind::RadioButton;
                    let before = (1..i).rev().filter(next_to).take_while(radio);
                    let after = (i + 1..self.nodes.len()).filter(next_to).take_while(radio);
                    let others: Vec<usize> = before.chain(after).collect();
                    for k in others {
                        self.nodes[k].checked = false;
                    }
                    self.nodes[i].checked = true;
                }
                _ => {}
            },
            Ok(UiEvent::Close) | Err(_) => {}
        }
    }
}

/// A value a control takes in a change.
#[derive(Clone, Debug, PartialEq)]
pub enum UiValue {
    Text(String),
    Number(f64),
    Index(Option<usize>),
}

/// What the person did with a dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
    /// A click on a button, check box or radio button.
    Click(usize),
    /// A new value for an edit field, a slider or a list.
    Change(usize, UiValue),
    /// The dialog's close box.
    Close,
}

impl UiEvent {
    /// The event as `show()` takes it.
    pub(crate) fn data(&self) -> Data {
        let event = |e: &str| ("event".to_string(), Data::String(e.into()));
        let id = |i: usize| ("id".to_string(), Data::Number(i as f64));
        match self {
            Self::Click(i) => Data::Object(vec![event("click"), id(*i)]),
            Self::Change(i, v) => {
                let value = match v {
                    UiValue::Text(t) => Data::String(t.clone()),
                    UiValue::Number(n) => Data::Number(*n),
                    UiValue::Index(Some(k)) => Data::Number(*k as f64),
                    UiValue::Index(None) => Data::Null,
                };
                Data::Object(vec![event("change"), id(*i), ("value".into(), value)])
            }
            Self::Close => Data::Object(vec![event("close")]),
        }
    }
}

/// Checks `event` against `dialog`. → the event as the dialog takes it: a slider's value clamped
/// to its range.
pub fn check_event(dialog: &ScriptUiDialog, event: UiEvent) -> Result<UiEvent, String> {
    let id = match &event {
        UiEvent::Close => return Ok(event),
        UiEvent::Click(i) | UiEvent::Change(i, _) => *i,
    };
    let Some(n) = dialog.nodes.get(id).filter(|_| id > 0) else { return Err(format!("the dialog has no control {id}")) };
    if !n.enabled || !n.visible {
        return Err(format!("the control {} is disabled or hidden", label(n)));
    }
    match event {
        UiEvent::Click(_) if n.kind.clicks() => Ok(event),
        UiEvent::Click(_) => Err(format!("the control {} cannot be clicked", label(n))),
        UiEvent::Change(_, UiValue::Text(t)) if n.kind == UiKind::EditText && !n.readonly => {
            if t.len() > MAX_TEXT_BYTES {
                return Err("the text is longer than 16 KiB".into());
            }
            Ok(UiEvent::Change(id, UiValue::Text(t)))
        }
        UiEvent::Change(_, UiValue::Number(v)) if n.kind == UiKind::Slider && v.is_finite() => {
            Ok(UiEvent::Change(id, UiValue::Number(v.clamp(n.min, n.max))))
        }
        UiEvent::Change(_, UiValue::Index(k)) if matches!(n.kind, UiKind::DropDownList | UiKind::ListBox) => match k {
            Some(k) if k >= n.items.len() => Err(format!("the list {} has no item {k}", label(n))),
            k => Ok(UiEvent::Change(id, UiValue::Index(k))),
        },
        UiEvent::Change(..) => Err(format!("the control {} cannot take that change", label(n))),
        UiEvent::Close => Ok(UiEvent::Close),
    }
}

fn label(n: &UiNode) -> String {
    let shown = if n.name.is_empty() { &n.text } else { &n.name };
    super::dialogs::cut_to(shown, 64).to_string()
}

impl ScriptUiDialog {
    /// The error each control's `onDraw` threw, after the control's name or text, and a note for
    /// each element whose `graphics` sets what the element is not drawn with: a text color or a
    /// font on an element other than a static text, a background on an edit field or a list,
    /// whose own look covers the background where it is drawn, and a font family other than the
    /// default one on a shown static text or a drawn string, since every font is drawn in the
    /// interface's face.
    pub fn draw_errors(&self) -> Vec<String> {
        let error = |n: &UiNode| n.graphics.as_ref()?.drawing.as_ref()?.error.clone();
        let styled = |n: &UiNode, g: &UiGraphics| {
            !matches!(n.kind, UiKind::StaticText) && (g.foreground.is_some() || g.disabled_foreground.is_some() || g.font != UiFont::default())
        };
        let covered = |n: &UiNode, g: &UiGraphics| {
            matches!(n.kind, UiKind::EditText | UiKind::ListBox | UiKind::DropDownList) && (g.background.is_some() || g.disabled_background.is_some())
        };
        let mut out: Vec<String> = self.nodes.iter().filter_map(|n| error(n).map(|e| format!("onDraw of {:?}: {e}", label(n)))).collect();
        // A control that is hidden, or inside a hidden group or panel, draws nothing to note.
        let shown = |mut i: usize| {
            for _ in 0..=self.nodes.len() {
                let Some(n) = self.nodes.get(i) else { return false };
                if !n.visible && i != 0 {
                    return false;
                }
                if i == 0 {
                    return true;
                }
                i = n.parent;
            }
            false
        };
        for (i, n) in self.nodes.iter().enumerate() {
            let Some(g) = n.graphics.as_deref().filter(|_| shown(i)) else { continue };
            if styled(n, g) {
                out.push(format!("graphics of {:?}: its own label is not drawn in its text color and font; only static text takes them", label(n)));
            }
            if covered(n, g) {
                out.push(format!("graphics of {:?}: its background shows only around the field; edit fields and lists keep their own", label(n)));
            }
            let default = UiFont::default().name;
            let drawn = g.drawing.as_ref().map_or(&[][..], |d| d.shapes.as_slice());
            let family = std::iter::once(&g.font)
                .filter(|_| matches!(n.kind, UiKind::StaticText) && g.shows_control())
                .chain(drawn.iter().filter_map(|s| match s {
                    UiShape::Text { font, .. } => Some(font),
                    _ => None,
                }))
                .map(|f| f.name.as_str())
                .find(|name| *name != default);
            if let Some(name) = family {
                let name = super::dialogs::cut_to(name, 64);
                out.push(format!(
                    "graphics of {:?}: text in the font {name:?} is drawn in the interface's face, at the font's size and style",
                    label(n)
                ));
            }
        }
        out
    }
}

/// A step of a `window` answer in `script.run`'s `answers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiStep {
    /// The control's name or text; none for a close.
    pub control: Option<String>,
    pub event: String,
    pub value: Option<Value>,
}

/// The steps of a `window` answer: `[{control, event: "click"} | {control, event: "change", value}
/// | {event: "close"}]`, where `control` is a string of at most 16 KiB and `value` a string, a
/// number or null.
pub(crate) fn parse_steps(v: &Value) -> Result<Vec<UiStep>, String> {
    let Some(list) = v.as_array() else { return Err("is a window's answer, whose `value` must be a list of steps".into()) };
    list.iter().enumerate().map(|(i, s)| step(s).ok_or_else(|| format!("has a step {i} that is not a valid click, change or close"))).collect()
}

fn step(s: &Value) -> Option<UiStep> {
    let o = s.as_object()?;
    if o.keys().any(|k| !matches!(k.as_str(), "control" | "event" | "value")) {
        return None;
    }
    let control = match o.get("control") {
        None => None,
        Some(Value::String(c)) if c.len() <= MAX_TEXT_BYTES => Some(c.clone()),
        Some(_) => return None,
    };
    let value = o.get("value").cloned();
    let event = o.get("event").and_then(Value::as_str)?;
    let fits = match event {
        "close" => control.is_none() && value.is_none(),
        "click" => control.is_some() && value.is_none(),
        "change" => control.is_some() && matches!(value, Some(Value::String(_) | Value::Number(_) | Value::Null)),
        _ => false,
    };
    fits.then(|| UiStep { control, event: event.to_string(), value })
}

/// The event `step` is for `dialog`.
pub(crate) fn step_event(dialog: &ScriptUiDialog, step: &UiStep) -> Result<UiEvent, String> {
    let Some(control) = &step.control else { return Ok(UiEvent::Close) };
    let Some(id) = dialog.find(control) else { return Err(format!("the dialog has no control named {}", super::dialogs::cut_to(control, 64))) };
    let event = match (step.event.as_str(), &step.value) {
        ("click", _) => UiEvent::Click(id),
        (_, Some(Value::String(t))) => UiEvent::Change(id, UiValue::Text(t.clone())),
        (_, Some(Value::Number(n))) if matches!(dialog.nodes[id].kind, UiKind::DropDownList | UiKind::ListBox) => match list_index(n) {
            Some(k) => UiEvent::Change(id, UiValue::Index(Some(k))),
            None => return Err("a list's `value` must be an item index or null".into()),
        },
        (_, Some(Value::Number(n))) => UiEvent::Change(id, UiValue::Number(n.as_f64().unwrap_or(f64::NAN))),
        (_, Some(Value::Null)) => UiEvent::Change(id, UiValue::Index(None)),
        _ => return Err("a change's `value` must be a string, a number or null".into()),
    };
    check_event(dialog, event)
}

/// A list's item index written as a JSON number: a whole number of 0 or more, as an integer or as
/// a float such as `1.0`; an index past the end stays past it. `None` for a fraction or a negative
/// number.
pub fn list_index(n: &serde_json::Number) -> Option<usize> {
    if let Some(k) = n.as_u64() {
        return Some(usize::try_from(k).unwrap_or(usize::MAX));
    }
    let f = n.as_f64()?;
    // `as` saturates a whole number too large for usize at usize::MAX.
    (f >= 0.0 && f.fract() == 0.0).then_some(f as usize)
}

fn field<'a>(fields: &'a [(String, Data)], name: &str) -> &'a Data {
    fields.iter().find(|(k, _)| k == name).map_or(&Data::Undefined, |(_, v)| v)
}

fn bad(what: &str) -> HostError {
    HostError::Type(format!("show: the dialog's description {what}"))
}

/// A finite number.
fn number(d: &Data) -> Option<f64> {
    match d {
        Data::Number(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn text(d: &Data, what: &str) -> Result<String, HostError> {
    match d {
        Data::String(s) if s.len() <= MAX_TEXT_BYTES => Ok(s.clone()),
        Data::String(_) => Err(HostError::Range(format!("show: {what} is longer than 16 KiB"))),
        _ => Err(bad(&format!("has no {what}"))),
    }
}

fn extent(n: f64) -> f32 {
    (n as f32).clamp(-MAX_EXTENT, MAX_EXTENT)
}

fn align_name(s: &str, horizontal: Option<bool>) -> Result<(Option<Align>, Option<Align>), HostError> {
    let a = match (s, horizontal) {
        ("left", Some(true) | None) => (Some(Align::Start), None),
        ("right", Some(true) | None) => (Some(Align::End), None),
        ("top", Some(false) | None) => (None, Some(Align::Start)),
        ("bottom", Some(false) | None) => (None, Some(Align::End)),
        ("center", _) => (Some(Align::Center), Some(Align::Center)),
        ("fill", _) => (Some(Align::Fill), Some(Align::Fill)),
        _ => return Err(HostError::Error(format!("show: there is no alignment {}", super::dialogs::cut_to(s, 64)))),
    };
    Ok(match horizontal {
        Some(true) => (a.0, None),
        Some(false) => (None, a.1),
        None => a,
    })
}

fn alignment(d: &Data) -> Result<(Option<Align>, Option<Align>), HostError> {
    match d {
        Data::Null | Data::Undefined => Ok((None, None)),
        Data::String(s) => align_name(s, None),
        Data::Array(a) if a.len() == 2 => {
            let part = |d: &Data, h: bool| match d {
                Data::String(s) => align_name(s, Some(h)),
                _ => Err(bad("has an alignment that is not a name")),
            };
            Ok((part(&a[0], true)?.0, part(&a[1], false)?.1))
        }
        _ => Err(bad("has an alignment that is not a name or a pair of names")),
    }
}

fn numbers<const N: usize>(d: &Data) -> Result<Option<[f64; N]>, HostError> {
    match d {
        Data::Null | Data::Undefined => Ok(None),
        Data::Array(a) if a.len() == N => {
            let mut out = [0.0; N];
            for (o, v) in out.iter_mut().zip(a) {
                *o = number(v).ok_or_else(|| bad("has a size that is not a number"))?;
            }
            Ok(Some(out))
        }
        _ => Err(bad("has a size with the wrong count of numbers")),
    }
}

/// The longest theme or font name, and the longest `onDraw` error a description gives.
const MAX_NAME_BYTES: usize = 256;
const MAX_DRAW_ERROR_BYTES: usize = 1024;
/// The work filling a dialog's drawn paths may take, in edge visits: VectorCraft's own limit.
pub const MAX_FILL_WORK: u64 = 1 << 26;

/// What the drawings of one description have used of their limits.
#[derive(Default)]
struct DrawCount {
    ops: usize,
    points: usize,
}

/// A brush's or pen's color.
fn paint(d: &Data) -> Result<UiPaint, HostError> {
    let Data::Object(f) = d else { return Err(bad("has a color that is not a brush or pen")) };
    match field(f, "type") {
        Data::String(t) if t == "solid" => {
            let Data::Array(c) = field(f, "color") else { return Err(bad("has a solid color without its numbers")) };
            if !(3..=4).contains(&c.len()) {
                return Err(bad("has a solid color without three or four numbers"));
            }
            let mut rgba = [1.0f32; 4];
            for (o, v) in rgba.iter_mut().zip(c) {
                *o = number(v).filter(|n| (0.0..=1.0).contains(n)).ok_or_else(|| bad("has a color number outside 0 to 1"))? as f32;
            }
            Ok(UiPaint::Solid(rgba))
        }
        Data::String(t) if t == "theme" => match field(f, "theme") {
            Data::String(name) if !name.is_empty() && name.len() <= MAX_NAME_BYTES => Ok(UiPaint::Theme(name.clone())),
            _ => Err(bad("has a theme color without a name")),
        },
        _ => Err(bad("has a color of a type that does not exist")),
    }
}

fn optional_paint(d: &Data) -> Result<Option<UiPaint>, HostError> {
    match d {
        Data::Null | Data::Undefined => Ok(None),
        d => paint(d).map(Some),
    }
}

fn font(d: &Data) -> Result<UiFont, HostError> {
    let Data::Object(f) = d else { return Err(bad("has a font that is not a font")) };
    let name = match field(f, "name") {
        Data::String(s) if s.len() <= MAX_NAME_BYTES => s.clone(),
        _ => return Err(bad("has a font without a name")),
    };
    let (bold, italic) = match field(f, "style") {
        Data::String(s) => match s.as_str() {
            "REGULAR" => (false, false),
            "BOLD" => (true, false),
            "ITALIC" => (false, true),
            "BOLDITALIC" => (true, true),
            _ => return Err(bad("has a font of a style that does not exist")),
        },
        _ => return Err(bad("has a font without a style")),
    };
    let size = number(field(f, "size")).filter(|s| *s > 0.0 && *s <= MAX_FONT_SIZE).ok_or_else(|| bad("has a font size out of range"))?;
    Ok(UiFont { name, bold, italic, size: size as f32 })
}

/// A drawn path's parts, counted against `count`.
fn path(d: &Data, count: &mut DrawCount) -> Result<Vec<PathPart>, HostError> {
    let Data::Array(parts) = d else { return Err(bad("has a drawn path that is not a list")) };
    let mut out = Vec::with_capacity(parts.len().min(MAX_PATH_POINTS));
    let mut points = 0usize;
    for p in parts {
        let Data::Array(a) = p else { return Err(bad("has a path part that is not a list")) };
        let n = |k: usize| a.get(k).and_then(number).ok_or_else(|| bad("has a path part without its numbers"));
        let side = |k: usize| match a.get(k) {
            Some(Data::Null) => Ok(None),
            Some(d) => number(d).filter(|s| *s >= 0.0).map(Some).ok_or_else(|| bad("has a path part with a negative or missing side")),
            None => Err(bad("has a path part without its numbers")),
        };
        let (part, cost) = match a.first() {
            Some(Data::String(s)) if s == "moveto" => (PathPart::Move(n(1)?, n(2)?), 1),
            Some(Data::String(s)) if s == "lineto" => (PathPart::Line(n(1)?, n(2)?), 1),
            Some(Data::String(s)) if s == "rect" => (PathPart::Rect(n(1)?, n(2)?, side(3)?, side(4)?), 4),
            Some(Data::String(s)) if s == "ellipse" => (PathPart::Ellipse(n(1)?, n(2)?, side(3)?, side(4)?), ELLIPSE_POINTS),
            Some(Data::String(s)) if s == "close" => (PathPart::Close, 0),
            _ => return Err(bad("has a path part of a kind that does not exist")),
        };
        points = points.saturating_add(cost);
        if points > MAX_PATH_POINTS {
            return Err(HostError::Range(format!("show: a path holds at most {MAX_PATH_POINTS} points")));
        }
        out.push(part);
    }
    count.points = count.points.saturating_add(points);
    if count.points > MAX_DRAW_POINTS {
        return Err(HostError::Range(format!("show: a dialog's drawings hold at most {MAX_DRAW_POINTS} path points")));
    }
    Ok(out)
}

/// One drawing operation.
fn draw_op(d: &Data, count: &mut DrawCount) -> Result<DrawOp, HostError> {
    let Data::Object(f) = d else { return Err(bad("has a drawing operation that is not an object")) };
    count.ops += 1;
    if count.ops > MAX_DRAW_OPS {
        return Err(HostError::Range(format!("show: a dialog's drawings hold at most {MAX_DRAW_OPS} operations")));
    }
    let p = paint(field(f, "paint"))?;
    Ok(match field(f, "op") {
        Data::String(s) if s == "fill" => DrawOp::Fill(p, path(field(f, "path"), count)?),
        Data::String(s) if s == "stroke" => {
            let width = match field(field_object(f, "paint"), "width") {
                Data::Undefined => 1.0,
                w => number(w).filter(|w| *w >= 0.0).ok_or_else(|| bad("has a pen width that is negative or not a number"))?,
            };
            DrawOp::Stroke(p, extent(width), path(field(f, "path"), count)?)
        }
        Data::String(s) if s == "text" => {
            let at = [
                extent(number(field(f, "x")).ok_or_else(|| bad("has a string without its place"))?),
                extent(number(field(f, "y")).ok_or_else(|| bad("has a string without its place"))?),
            ];
            DrawOp::Text(p, text(field(f, "text"), "a drawn string")?, at, font(field(f, "font"))?)
        }
        _ => return Err(bad("has a drawing operation of a kind that does not exist")),
    })
}

/// The fields of the object `name` of `fields`; none when it is not an object.
fn field_object<'a>(fields: &'a [(String, Data)], name: &str) -> &'a [(String, Data)] {
    match field(fields, name) {
        Data::Object(f) => f,
        _ => &[],
    }
}

/// A control's `graphics` part.
fn graphics(d: &Data, count: &mut DrawCount) -> Result<Option<Box<UiGraphics>>, HostError> {
    let f = match d {
        Data::Undefined | Data::Null => return Ok(None),
        Data::Object(f) => f,
        _ => return Err(bad("has a graphics object that is not an object")),
    };
    let drawing = match field(f, "drawing") {
        Data::Undefined | Data::Null => None,
        Data::Object(dr) => {
            let Data::Array(list) = field(dr, "ops") else { return Err(bad("has a drawing without its operations")) };
            let ops = list.iter().map(|op| draw_op(op, count)).collect::<Result<Vec<_>, _>>()?;
            let control_at = number(field(dr, "control")).filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| (n as usize).min(ops.len()));
            let error = match field(dr, "error") {
                Data::String(e) => Some(super::dialogs::cut_to(e, MAX_DRAW_ERROR_BYTES).to_string()),
                _ => None,
            };
            Some(UiDrawing { shapes: Vec::new(), control_at, error, ops })
        }
        _ => return Err(bad("has a drawing that is not an object")),
    };
    let font = match field(f, "font") {
        Data::Undefined | Data::Null => UiFont::default(),
        d => font(d)?,
    };
    Ok(Some(Box::new(UiGraphics {
        background: optional_paint(field(f, "background"))?,
        foreground: optional_paint(field(f, "foreground"))?,
        disabled_background: optional_paint(field(f, "disabledBackground"))?,
        disabled_foreground: optional_paint(field(f, "disabledForeground"))?,
        font,
        drawing,
    })))
}

/// The figures of `parts` in a control `w` by `h` pixels, each with whether it is closed.
fn figures(parts: &[PathPart], w: f32, h: f32) -> Vec<(Vec<UiPoint>, bool)> {
    let mut out: Vec<(Vec<UiPoint>, bool)> = Vec::new();
    let mut open: Vec<UiPoint> = Vec::new();
    let mut start: Option<UiPoint> = None;
    let at = |x: f64, y: f64| [extent(x), extent(y)];
    let area = |x: f64, y: f64, sw: Option<f64>, sh: Option<f64>| {
        let (x, y) = (extent(x), extent(y));
        (x, y, sw.map_or((w - x).max(0.0), extent), sh.map_or((h - y).max(0.0), extent))
    };
    let flush = |open: &mut Vec<UiPoint>, out: &mut Vec<(Vec<UiPoint>, bool)>, closed: bool| {
        if !open.is_empty() {
            out.push((std::mem::take(open), closed));
        }
    };
    for part in parts {
        match *part {
            PathPart::Move(x, y) => {
                flush(&mut open, &mut out, false);
                open.push(at(x, y));
                start = Some(at(x, y));
            }
            PathPart::Line(x, y) => {
                if open.is_empty() {
                    open.extend(start);
                }
                open.push(at(x, y));
            }
            PathPart::Rect(x, y, sw, sh) => {
                flush(&mut open, &mut out, false);
                let (x, y, rw, rh) = area(x, y, sw, sh);
                out.push((vec![[x, y], [x + rw, y], [x + rw, y + rh], [x, y + rh]], true));
                start = Some([x, y]);
            }
            PathPart::Ellipse(x, y, sw, sh) => {
                flush(&mut open, &mut out, false);
                let (x, y, ew, eh) = area(x, y, sw, sh);
                let (cx, cy, rx, ry) = (x + ew / 2.0, y + eh / 2.0, ew / 2.0, eh / 2.0);
                let ring = (0..ELLIPSE_POINTS)
                    .map(|k| {
                        let t = std::f32::consts::TAU * k as f32 / ELLIPSE_POINTS as f32;
                        [cx + rx * t.cos(), cy + ry * t.sin()]
                    })
                    .collect();
                out.push((ring, true));
                start = Some([x, y]);
            }
            PathPart::Close => flush(&mut open, &mut out, true),
        }
    }
    flush(&mut open, &mut out, false);
    out
}

/// The pieces that cover `figures`, each closed, by the nonzero rule: quadrilaterals between
/// horizontal lines through every corner and every crossing of two edges. `work` counts the edge
/// visits against [`MAX_FILL_WORK`].
fn fill_pieces(figures: &[(Vec<UiPoint>, bool)], work: &mut u64) -> Result<Vec<Vec<UiPoint>>, HostError> {
    // Each edge from its top end to its bottom end, as x at y = top, the top and bottom y, the x
    // per y, and +1 for an edge drawn downwards.
    let mut edges: Vec<(f64, f64, f64, f64, i32)> = Vec::new();
    for (points, _) in figures {
        let n = points.len();
        if n < 3 {
            continue;
        }
        for k in 0..n {
            let (a, b) = (points[k], points[(k + 1) % n]);
            let (ax, ay, bx, by) = (f64::from(a[0]), f64::from(a[1]), f64::from(b[0]), f64::from(b[1]));
            if ay == by {
                continue;
            }
            let (top, bottom, dir) = if ay < by { ((ax, ay), (bx, by), 1) } else { ((bx, by), (ax, ay), -1) };
            edges.push((top.0, top.1, bottom.1, (bottom.0 - top.0) / (bottom.1 - top.1), dir));
        }
    }
    let x_at = |e: &(f64, f64, f64, f64, i32), y: f64| e.0 + (y - e.1) * e.3;
    let pairs = (edges.len() as u64).saturating_mul(edges.len() as u64) / 2;
    *work = work.saturating_add(pairs);
    if *work > MAX_FILL_WORK {
        return Err(HostError::Range("show: the dialog's drawn paths are too complex to fill".into()));
    }
    let mut ys: Vec<f64> = edges.iter().flat_map(|e| [e.1, e.2]).collect();
    for (k, e) in edges.iter().enumerate() {
        for f in &edges[k + 1..] {
            let (lo, hi) = (e.1.max(f.1), e.2.min(f.2));
            if hi <= lo {
                continue;
            }
            let (d0, d1) = (x_at(e, lo) - x_at(f, lo), x_at(e, hi) - x_at(f, hi));
            if d0 * d1 < 0.0 {
                ys.push(lo + (hi - lo) * d0 / (d0 - d1));
            }
        }
    }
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    *work = work.saturating_add((ys.len() as u64).saturating_mul(edges.len() as u64));
    if *work > MAX_FILL_WORK {
        return Err(HostError::Range("show: the dialog's drawn paths are too complex to fill".into()));
    }
    let mut pieces = Vec::new();
    for band in ys.windows(2) {
        let (y0, y1) = (band[0], band[1]);
        let mid = (y0 + y1) / 2.0;
        let mut active: Vec<(f64, f64, f64, i32)> =
            edges.iter().filter(|e| e.1 <= mid && e.2 >= mid).map(|e| (x_at(e, mid), x_at(e, y0), x_at(e, y1), e.4)).collect();
        active.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        let mut left = (0.0, 0.0);
        for (_, x0, x1, dir) in active {
            let was = winding;
            winding += dir;
            if was == 0 && winding != 0 {
                left = (x0, x1);
            } else if was != 0 && winding == 0 {
                let p = |x: f64, y: f64| [x as f32, y as f32];
                pieces.push(vec![p(left.0, y0), p(x0, y0), p(x1, y1), p(left.1, y1)]);
            }
        }
    }
    Ok(pieces)
}

/// Makes the shapes of each control's drawing, now that the dialog is laid out.
fn draw(d: &mut ScriptUiDialog) -> Result<(), HostError> {
    let mut work = 0u64;
    for n in &mut d.nodes {
        let (w, h) = (n.rect.w, n.rect.h);
        let Some(drawing) = n.graphics.as_mut().and_then(|g| g.drawing.as_mut()) else { continue };
        let mut shapes = Vec::with_capacity(drawing.ops.len());
        for op in &drawing.ops {
            shapes.push(match op {
                DrawOp::Fill(p, parts) => UiShape::Fill { paint: p.clone(), pieces: fill_pieces(&figures(parts, w, h), &mut work)? },
                DrawOp::Stroke(p, width, parts) => UiShape::Stroke { paint: p.clone(), width: *width, figures: figures(parts, w, h) },
                DrawOp::Text(p, t, at, font) => UiShape::Text { paint: p.clone(), text: t.clone(), at: *at, font: font.clone() },
            });
        }
        drawing.shapes = shapes;
    }
    Ok(())
}

/// Reads, checks and lays out a dialog's description.
pub fn parse(d: &Data) -> Result<ScriptUiDialog, HostError> {
    let Data::Object(top) = d else { return Err(bad("is not an object")) };
    let Data::Array(list) = field(top, "nodes") else { return Err(bad("has no list of controls")) };
    if list.is_empty() {
        return Err(bad("has no dialog"));
    }
    if list.len() > MAX_CONTROLS + 1 {
        return Err(HostError::Range(format!("show: a dialog can hold at most {MAX_CONTROLS} controls")));
    }
    let mut nodes: Vec<UiNode> = Vec::with_capacity(list.len());
    let mut depth: Vec<usize> = Vec::with_capacity(list.len());
    let mut items_total = 0usize;
    let mut count = DrawCount::default();
    for (i, n) in list.iter().enumerate() {
        let Data::Object(f) = n else { return Err(bad("has a control that is not an object")) };
        let kind = match field(f, "kind") {
            Data::String(k) => UiKind::parse(k).ok_or_else(|| bad("has a control of a kind that does not exist"))?,
            _ => return Err(bad("has a control without a kind")),
        };
        let parent = number(field(f, "parent")).ok_or_else(|| bad("has a control without its container"))?;
        let parent = if i == 0 {
            if kind != UiKind::Dialog || parent != -1.0 {
                return Err(bad("does not start with the dialog"));
            }
            0
        } else {
            let p = parent as usize;
            if parent < 0.0 || parent.fract() != 0.0 || p >= i || kind == UiKind::Dialog {
                return Err(bad("has a control before its container"));
            }
            if !nodes[p].kind.container() {
                return Err(bad("has a control inside a control that holds none"));
            }
            p
        };
        let level = if i == 0 { 0 } else { depth[parent] + 1 };
        if level > MAX_DEPTH {
            return Err(HostError::Range(format!("show: controls can be nested at most {MAX_DEPTH} deep")));
        }
        depth.push(level);
        let flag = |name: &str| matches!(field(f, name), Data::Bool(true));
        let (parent_enabled, parent_visible) = if i == 0 { (true, true) } else { (nodes[parent].enabled, nodes[parent].visible) };
        let items = match field(f, "items") {
            Data::Array(a) => a.iter().map(|t| text(t, "a list item's text")).collect::<Result<Vec<_>, _>>()?,
            _ => Vec::new(),
        };
        items_total = items_total.saturating_add(items.len());
        if items_total > MAX_ITEMS {
            return Err(HostError::Range(format!("show: a dialog's lists hold at most {MAX_ITEMS} items in all")));
        }
        let selection = number(field(f, "selection")).map(|k| k as usize).filter(|k| *k < items.len());
        let (min, max) = (number(field(f, "minvalue")).unwrap_or(0.0), number(field(f, "maxvalue")).unwrap_or(100.0));
        if min > max {
            return Err(HostError::Range("show: a slider's or progress bar's minvalue is larger than its maxvalue".into()));
        }
        let orientation = match field(f, "orientation") {
            Data::String(s) if s == "row" => Orientation::Row,
            Data::String(s) if s == "column" => Orientation::Column,
            Data::String(s) if s == "stack" => Orientation::Stack,
            Data::Undefined => Orientation::Column,
            _ => return Err(HostError::Error("show: a container's orientation must be row, column or stack".into())),
        };
        let bounds = numbers::<4>(field(f, "bounds"))?.map(|[l, t, r, b]| {
            let (l, t) = (extent(l), extent(t));
            UiRect { x: l, y: t, w: (extent(r) - l).clamp(0.0, MAX_EXTENT), h: (extent(b) - t).clamp(0.0, MAX_EXTENT) }
        });
        // A width or height of 0 or less leaves that side to the layout.
        let sides = |name: &str| -> Result<[Option<f32>; 2], HostError> {
            Ok(numbers::<2>(field(f, name))?.map_or([None, None], |[w, h]| [(w > 0.0).then(|| extent(w)), (h > 0.0).then(|| extent(h))]))
        };
        let (size, min_size, max_size) = (sides("size")?, sides("min")?, sides("max")?);
        let margins = numbers::<4>(field(f, "margins"))?.map_or([0.0; 4], |m| m.map(|v| extent(v).max(0.0)));
        nodes.push(UiNode {
            kind,
            id: number(field(f, "id")).filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n < 9.0e15).map_or(i as u64, |n| n as u64),
            parent,
            name: text(field(f, "name"), "a control's name")?,
            text: text(field(f, "text"), "a control's text")?,
            enabled: flag("enabled") && parent_enabled,
            visible: flag("visible") && parent_visible,
            checked: flag("value"),
            value: number(field(f, "value")).unwrap_or(0.0).clamp(min, max),
            min,
            max,
            items,
            items_revision: number(field(f, "itemsRevision")).map_or(0, |n| n as u64),
            selection,
            revision: number(field(f, "revision")).unwrap_or(0.0),
            multiline: flag("multiline"),
            readonly: flag("readonly"),
            rect: UiRect::default(),
            orientation,
            align_children: alignment(field(f, "alignChildren"))?,
            alignment: alignment(field(f, "alignment"))?,
            spacing: number(field(f, "spacing")).map_or(0.0, |s| extent(s).max(0.0)),
            margins,
            size,
            min_size,
            max_size,
            bounds,
            // At most as many characters as the longest text holds.
            characters: number(field(f, "characters")).filter(|c| *c > 0.0).map(|c| (c as f32).min(MAX_TEXT_BYTES as f32)),
            graphics: graphics(field(f, "graphics"), &mut count)?,
        });
    }
    let target = |name: &str| number(field(top, name)).map(|k| k as usize).filter(|k| nodes.get(*k).is_some_and(|n| n.kind == UiKind::Button));
    let (default_element, cancel_element) = (target("defaultElement"), target("cancelElement"));
    let mut dialog = ScriptUiDialog { nodes, default_element, cancel_element, shown: 0 };
    layout(&mut dialog);
    draw(&mut dialog)?;
    Ok(dialog)
}

/// A control's own size, by VectorCraft's estimates.
fn own_size(n: &UiNode) -> [f32; 2] {
    let chars = |s: &str| s.chars().count() as f32;
    let widest = |lines: &mut dyn Iterator<Item = &str>| lines.map(chars).fold(0.0, f32::max);
    let lines = |s: &str| s.lines().count().max(1) as f32;
    let longest_item = n.items.iter().map(|t| chars(t)).fold(0.0, f32::max);
    // `characters` reserves room for that many characters, however long the text is now.
    let reserved = n.characters.unwrap_or(0.0);
    match n.kind {
        UiKind::StaticText => {
            // A font set on the graphics object scales the estimate from its 12 points.
            let scale = n.graphics.as_ref().map_or(1.0, |g| g.font.size / DEFAULT_FONT_SIZE as f32);
            [widest(&mut n.text.lines()).max(reserved) * CHAR * scale + 4.0, lines(&n.text) * LINE * scale + 4.0]
        }
        UiKind::Button => [(chars(&n.text) * CHAR + 24.0).max(80.0), 24.0],
        UiKind::CheckBox | UiKind::RadioButton => [chars(&n.text) * CHAR + 24.0, 20.0],
        UiKind::EditText if n.multiline => {
            [(widest(&mut n.text.lines()).max(reserved) * CHAR + 12.0).max(160.0), lines(&n.text).max(3.0) * LINE + 10.0]
        }
        UiKind::EditText => [(chars(&n.text).max(reserved) * CHAR + 12.0).max(80.0), 24.0],
        UiKind::DropDownList => [(longest_item * CHAR + 40.0).max(100.0), 24.0],
        UiKind::ListBox => [(longest_item * CHAR + 24.0).max(120.0), (n.items.len() as f32).clamp(3.0, 10.0) * 18.0 + 6.0],
        UiKind::Slider => [160.0, 20.0],
        UiKind::ProgressBar => [160.0, 12.0],
        UiKind::Dialog | UiKind::Group | UiKind::Panel => [0.0, 0.0],
    }
}

/// Lays the dialog out: each control's size from the last to the first, then each place from the
/// first to the last.
fn layout(d: &mut ScriptUiDialog) {
    let n = d.nodes.len();
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, node) in d.nodes.iter().enumerate().skip(1) {
        kids[node.parent].push(i);
    }
    let mut size = vec![[0.0f32; 2]; n];
    for i in (0..n).rev() {
        let node = &d.nodes[i];
        let mut s = if node.kind.container() {
            let [l, t, r, b] = node.margins;
            let (mut main, mut cross, mut count, mut reach) = (0.0f32, 0.0f32, 0usize, [0.0f32; 2]);
            for &k in &kids[i] {
                // A hidden control, and everything in it, takes no room.
                if !d.nodes[k].visible {
                    continue;
                }
                if let Some(bounds) = d.nodes[k].bounds {
                    reach = [reach[0].max(bounds.x + bounds.w), reach[1].max(bounds.y + bounds.h)];
                    continue;
                }
                let [w, h] = size[k];
                count += 1;
                match node.orientation {
                    Orientation::Row => (main, cross) = (main + w, cross.max(h)),
                    Orientation::Column => (main, cross) = (main + h, cross.max(w)),
                    Orientation::Stack => (main, cross) = (main.max(w), cross.max(h)),
                }
            }
            if node.orientation != Orientation::Stack {
                main += node.spacing * count.saturating_sub(1) as f32;
            }
            let (w, h) = match node.orientation {
                Orientation::Row | Orientation::Stack => (main, cross),
                Orientation::Column => (cross, main),
            };
            [(w + l + r).max(reach[0]), (h + t + b).max(reach[1])]
        } else {
            own_size(node)
        };
        for axis in 0..2 {
            if let Some(v) = node.size[axis] {
                s[axis] = v;
            }
            if let Some(v) = node.min_size[axis] {
                s[axis] = s[axis].max(v);
            }
            if let Some(v) = node.max_size[axis] {
                s[axis] = s[axis].min(v);
            }
        }
        if let Some(b) = node.bounds {
            s = [b.w, b.h];
        }
        size[i] = [s[0].clamp(0.0, MAX_EXTENT), s[1].clamp(0.0, MAX_EXTENT)];
    }
    d.nodes[0].rect = UiRect { x: 0.0, y: 0.0, w: size[0][0], h: size[0][1] };
    for i in 0..n {
        if !d.nodes[i].kind.container() {
            continue;
        }
        let node = d.nodes[i].clone();
        let [l, t, r, b] = node.margins;
        let (x, y) = (node.rect.x + l, node.rect.y + t);
        let (cw, ch) = ((node.rect.w - l - r).max(0.0), (node.rect.h - t - b).max(0.0));
        let mut cursor = 0.0f32;
        for &k in &kids[i] {
            let kid = &d.nodes[k];
            let rect = if !kid.visible {
                UiRect { x, y, w: 0.0, h: 0.0 }
            } else if let Some(bounds) = kid.bounds {
                UiRect { x: node.rect.x + bounds.x, y: node.rect.y + bounds.y, w: bounds.w, h: bounds.h }
            } else {
                let [w, h] = size[k];
                let h_align = kid.alignment.0.or(node.align_children.0).unwrap_or(Align::Center);
                let v_align = kid.alignment.1.or(node.align_children.1).unwrap_or(Align::Center);
                let max = kid.max_size;
                // A control that fills its container's room stays within its maximum.
                let place = |align: Align, own: f32, room: f32, axis: usize| match align {
                    Align::Start => (0.0, own),
                    Align::End => ((room - own).max(0.0), own),
                    Align::Center => (((room - own) / 2.0).max(0.0), own),
                    Align::Fill => (0.0, max[axis].map_or(room.max(own), |m| room.max(own).min(m.max(own)))),
                };
                match node.orientation {
                    Orientation::Row => {
                        let (dy, kh) = place(v_align, h, ch, 1);
                        let r = UiRect { x: x + cursor, y: y + dy, w, h: kh };
                        cursor += w + node.spacing;
                        r
                    }
                    Orientation::Column => {
                        let (dx, kw) = place(h_align, w, cw, 0);
                        let r = UiRect { x: x + dx, y: y + cursor, w: kw, h };
                        cursor += h + node.spacing;
                        r
                    }
                    Orientation::Stack => {
                        let (dx, kw) = place(h_align, w, cw, 0);
                        let (dy, kh) = place(v_align, h, ch, 1);
                        UiRect { x: x + dx, y: y + dy, w: kw, h: kh }
                    }
                }
            };
            d.nodes[k].rect = UiRect {
                x: rect.x.clamp(-MAX_EXTENT, MAX_EXTENT),
                y: rect.y.clamp(-MAX_EXTENT, MAX_EXTENT),
                w: rect.w.clamp(0.0, MAX_EXTENT),
                h: rect.h.clamp(0.0, MAX_EXTENT),
            };
        }
    }
}

/// The dialog of one `show()`: the steps left for a run with nobody to ask, and how many events it
/// took.
pub(crate) struct Showing {
    pub(crate) dialog: ScriptUiDialog,
    pub(crate) steps: Option<std::collections::VecDeque<UiStep>>,
    pub(crate) events: u64,
    /// The different errors the controls' `onDraw` handlers threw, at most [`MAX_DRAW_ERRORS`].
    pub(crate) draw_errors: Vec<String>,
}

/// The most different `onDraw` errors the report keeps for one dialog: VectorCraft's own limit.
pub const MAX_DRAW_ERRORS: usize = 16;

/// Keep up to the diagnostic limit, returning only messages added since the previous drawing.
pub(crate) fn retain_draw_errors(kept: &mut Vec<String>, errors: Vec<String>) -> Vec<String> {
    let mut new = Vec::new();
    for e in errors {
        if kept.len() < MAX_DRAW_ERRORS && !kept.contains(&e) {
            kept.push(e.clone());
            new.push(e);
        }
    }
    new
}

impl Showing {
    pub(crate) fn add_draw_errors(&mut self, errors: Vec<String>) -> Vec<String> {
        retain_draw_errors(&mut self.draw_errors, errors)
    }

    /// The report's record of the dialog, with its `answer`: the result of `show()`, `"stop"`,
    /// `"missing"` or `"error"`.
    pub(crate) fn record(&self, answer: Value) -> Value {
        let mut r = Map::new();
        r.insert("kind".into(), json!("window"));
        r.insert("title".into(), json!(super::dialogs::cut_to(self.dialog.title(), super::dialogs::MAX_TITLE_BYTES)));
        r.insert("controls".into(), json!(self.dialog.nodes.len().saturating_sub(1)));
        r.insert("events".into(), json!(self.events));
        if !self.draw_errors.is_empty() {
            r.insert("drawErrors".into(), json!(self.draw_errors));
        }
        r.insert("answer".into(), answer);
        Value::Object(r)
    }
}

/// The host function `name` of `Window`, for the run `link` holds.
fn function(link: &super::Link, f: fn(&Host, &[Data]) -> Result<Data, HostError>) -> HostItem {
    let l = link.clone();
    HostItem::Function(Rc::new(move |a| f(&*super::current(&l)?, &a)))
}

/// Adds `Window` to the realm, for the run `link` holds.
pub(super) fn install(realm: &mut Realm, link: &super::Link) -> Result<(), RunError> {
    realm.define_script_ui(vec![
        ("open".into(), function(link, open)),
        ("wait".into(), function(link, wait)),
        ("end".into(), function(link, end)),
        ("palette".into(), function(link, palette)),
        ("paletteShow".into(), function(link, palette_show)),
        ("paletteUpdate".into(), function(link, palette_update)),
        ("paletteHide".into(), function(link, palette_hide)),
        ("paletteClose".into(), function(link, palette_close)),
        ("paletteEvent".into(), function(link, palette_event)),
        ("paletteTake".into(), function(link, palette_take)),
        ("palettePending".into(), function(link, palette_pending)),
        ("paletteDraw".into(), function(link, palette_draw)),
    ])
}

/// The error of `new Window("palette")` in a run without a named engine.
pub const PALETTE_NEEDS_ENGINE: &str = "Window: a palette needs a named engine, which keeps its controls and handlers after the script ends; put a #targetengine line with a name other than main at the top of the script";

/// The named engine of the run, for a palette.
fn palette_engine(host: &Host) -> Result<&str, HostError> {
    host.engine.as_deref().ok_or_else(|| HostError::Error(PALETTE_NEEDS_ENGINE.into()))
}

/// A palette's id as a script holds it: a whole number from 1, or none.
fn palette_id(d: Option<&Data>) -> Option<u64> {
    match d {
        Some(Data::Number(n)) if *n >= 1.0 && n.fract() == 0.0 && *n < 9.0e15 => Some(*n as u64),
        _ => None,
    }
}

/// `new Window("palette")`: refused in a run without a named engine.
fn palette(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    palette_engine(host)?;
    Ok(Data::Undefined)
}

/// A palette's `show()`, with its description and its id (none the first time). → its id.
fn palette_show(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    let dialog = described(host, args)?;
    let id = palette_id(args.get(1));
    let grants = host.disk.borrow().own().to_string();
    let errors = dialog.draw_errors();
    let id =
        host.session.borrow_mut().script_palettes.show(id, &engine, (host.file.clone(), grants, &host.actions), dialog).map_err(HostError::Range)?;
    report_palette_draw_errors(host, id, &engine, errors);
    Ok(Data::Number(id as f64))
}

/// Extracts onDraw exceptions from a temporary palette description without validating or laying out controls.
fn palette_description_errors(description: &Data) -> Vec<String> {
    let Data::Object(root) = description else { return Vec::new() };
    let Data::Array(nodes) = field(root, "nodes") else { return Vec::new() };
    nodes
        .iter()
        .take(MAX_CONTROLS + 1)
        .filter_map(|node| {
            let Data::Object(node) = node else { return None };
            let drawing = field_object(field_object(node, "graphics"), "drawing");
            let Data::String(error) = field(drawing, "error") else { return None };
            let label = match field(node, "name") {
                Data::String(name) if !name.is_empty() => name.as_str(),
                _ => match field(node, "text") {
                    Data::String(text) => text.as_str(),
                    _ => "",
                },
            };
            let label = super::dialogs::cut_to(label, 64);
            let error = super::dialogs::cut_to(error, MAX_DRAW_ERROR_BYTES);
            Some(format!("onDraw of {label:?}: {error}"))
        })
        .collect()
}

/// The palette `id`'s controls as a handler, `add()` or `update()` left them.
fn palette_update(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    if matches!(args.get(2), Some(Data::Bool(true))) {
        host.charge_call(args.iter().map(super::data_size).sum())?;
        if let (Some(description), Some(id)) = (args.first(), palette_id(args.get(1))) {
            report_palette_draw_errors(host, id, &engine, palette_description_errors(description));
        }
        return Ok(Data::Undefined);
    }
    let dialog = described(host, args)?;
    if let Some(id) = palette_id(args.get(1)) {
        let errors = dialog.draw_errors();
        if host.session.borrow_mut().script_palettes.update(id, &engine, dialog) {
            report_palette_draw_errors(host, id, &engine, errors);
        }
    }
    Ok(Data::Undefined)
}

fn report_palette_draw_errors(host: &Host, id: u64, engine: &str, errors: Vec<String>) {
    let new = host.session.borrow_mut().script_palettes.draw_errors(id, engine, errors);
    for e in new {
        host.write(&e, true);
    }
}

/// A palette's `update()` in the script's own code asks whether the app draws the palette now
/// ([`Host::update_drawn`]). → `true` when it does, and the script then gives the palette's
/// controls through `paletteUpdate`.
fn palette_draw(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    palette_engine(host)?;
    Ok(Data::Bool(host.update_drawn()))
}

/// A palette's `update()` takes the oldest event the person gave a palette of the run's engine,
/// which no run has handled yet, as `paletteEvent` gives it; `null` when none waits. Until the next
/// `palettePending`, `app.doScript` plays the actions of the run that showed the event's palette.
fn palette_take(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    let taken = host.session.borrow_mut().script_palettes.take_for(&engine);
    let (data, actions) = match taken {
        Some((queued, actions)) => (event_data(queued), Some(actions)),
        None => (Data::Null, None),
    };
    *host.palette_actions.borrow_mut() = actions;
    Ok(data)
}

/// Whether an event waits for a palette of the run's engine, which a palette's `update()` asks
/// before it gives the palettes' controls and takes the event with `paletteTake`, and once more
/// after the event's handlers end. `app.doScript` then plays the run's own actions again.
fn palette_pending(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    *host.palette_actions.borrow_mut() = None;
    let engine = palette_engine(host)?.to_string();
    Ok(Data::Bool(host.session.borrow().script_palettes.waits_for(&engine)))
}

fn palette_hide(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    if let Some(id) = palette_id(args.first()) {
        host.session.borrow_mut().script_palettes.hide(id, &engine);
    }
    Ok(Data::Undefined)
}

fn palette_close(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let engine = palette_engine(host)?.to_string();
    if let Some(id) = palette_id(args.first()) {
        host.session.borrow_mut().script_palettes.close(id, &engine);
    }
    Ok(Data::Undefined)
}

/// The event a palette handler's run is for, once: `{palette, event, id, value, element, items}`,
/// as `show()` takes a dialog's event with the palette's id added, the id of a click's or a
/// change's control (`element`, [`UiNode::id`]), which the run finds the control by, and for a
/// list's change the items the palette showed; `null` for any other run, and after the first call.
fn palette_event(host: &Host, _: &[Data]) -> Result<Data, HostError> {
    let Some(queued) = host.palette_event.borrow_mut().take() else { return Ok(Data::Null) };
    Ok(event_data(queued))
}

/// The waiting event `queued` as a script takes it ([`palette_event`]).
fn event_data(queued: Queued) -> Data {
    let Data::Object(mut fields) = queued.event.data() else { return Data::Null };
    fields.push(("palette".into(), Data::Number(queued.palette as f64)));
    if let Some(element) = queued.element {
        fields.push(("element".into(), Data::Number(element as f64)));
    }
    if let Some((items, revision)) = queued.list {
        fields.push(("items".into(), Data::Array(items.into_iter().map(Data::String).collect())));
        fields.push(("revision".into(), Data::Number(revision)));
    }
    Data::Object(fields)
}

fn described(host: &Host, args: &[Data]) -> Result<ScriptUiDialog, HostError> {
    host.charge_call(args.iter().map(super::data_size).sum())?;
    parse(args.first().unwrap_or(&Data::Undefined))
}

/// Keeps the `onDraw` errors of `errors` in the report's record of the dialog that is showing,
/// and writes each one it did not have yet to the run's console.
fn report_draw_errors(host: &Host, errors: Vec<String>) {
    for e in host.dialogs.window_draw_errors(errors) {
        host.write(&e, true);
    }
}

fn open(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let dialog = described(host, args)?;
    host.dialogs.window_open(dialog, &|e| host.write(e, true))?;
    Ok(Data::Undefined)
}

fn wait(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let dialog = described(host, args)?;
    report_draw_errors(host, dialog.draw_errors());
    host.dialogs.window_wait(dialog)
}

fn end(host: &Host, args: &[Data]) -> Result<Data, HostError> {
    let result = number(args.first().unwrap_or(&Data::Undefined)).unwrap_or(0.0);
    let normal = matches!(args.get(1), Some(Data::Bool(true)));
    host.dialogs.window_end(result, normal)?;
    Ok(Data::Undefined)
}
