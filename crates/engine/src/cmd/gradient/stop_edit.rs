//! The `stop` edits of `paint.editGradient`. Each targeted gradient changes, adds, copies or removes one stop of its own,
//! or exchanges the colors of two of them, and keeps its other stops.

use serde_json::Value;
use vectorcraft_color::gradient::{MIDPOINT_RANGE, StopMatcher, add_stop, duplicate_stop, move_stop, remove_stop, sampled_stop, swap_stop_colors};
use vectorcraft_color::{Color, Gradient, GradientStop, cms};
use vectorcraft_doc::inks::shown_gradient_in;
use vectorcraft_doc::{ColorMode, Document, NodeId};

use super::super::colormgmt::doc_cms;
use super::super::paint::{StoreIn, stored_color};
use super::{Parsed, TINT_SOURCE, color_mode, color_value, convert_color_mode, tint_source};

/// What the edits of one command read besides its params.
#[derive(Clone, Copy, Default)]
pub(super) struct EditContext<'a> {
    /// The model new RGB colors are stored in ([`super::super::paint::new_color_model`]).
    pub(super) model: Option<&'a StoreIn>,
    /// The document that holds the gradients.
    pub(super) doc: Option<&'a Document>,
    /// The stops that the indices of a `stop` edit with `matching` count in.
    pub(super) stops: Option<&'a StopMatcher>,
    /// Whether the gradients are in the opacity mask that is being edited.
    pub(super) in_mask: bool,
}

impl EditContext<'_> {
    /// The context for the gradients of the object `id`.
    pub(super) fn on(self, id: NodeId) -> Self {
        let in_mask = self.doc.is_some_and(|doc| doc.mask_edit.is_some_and(|mask| doc.layer_of(id) == Some(mask.layer)));
        Self { in_mask, ..self }
    }

    /// A stop for `g` at `offset`, in the color and opacity that the document shows there: neighboring stops of two spot
    /// inks print over each other, and a CMYK document mixes the inks that the colors of the stops separate into. The art
    /// of an opacity mask is drawn in the colors on screen, so it mixes those in every document.
    fn shown_stop(&self, g: &Gradient, offset: f32) -> GradientStop {
        let Some(doc) = self.doc else { return sampled_stop(g, offset, None, false) };
        let cmyk = doc.color_mode == ColorMode::Cmyk;
        let in_inks = cmyk && !self.in_mask;
        let sample = || {
            let spots = shown_gradient_in(doc, g, self.in_mask);
            let shown = spots.as_ref().unwrap_or(g);
            let inked = if in_inks { shown.in_inks(Color::inks) } else { None };
            let mut stop = sampled_stop(g, offset, Some(inked.as_ref().unwrap_or(shown)), in_inks);
            stop.color = stored_color(self.model, stop.color);
            stop
        };
        if cmyk { cms::with_active(doc_cms(doc), sample) } else { sample() }
    }
}

/// What a `stop` edit does, as its `action` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopAction {
    Edit,
    Add,
    Copy,
    Remove,
    SwapColors,
}

impl StopAction {
    const ALL: [Self; 5] = [Self::Edit, Self::Add, Self::Copy, Self::Remove, Self::SwapColors];

    fn name(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Add => "add",
            Self::Copy => "copy",
            Self::Remove => "remove",
            Self::SwapColors => "swapColors",
        }
    }

    /// The fields it takes besides those of every edit ([`SHARED`]).
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Edit => &["index", "color", "swatch", "tint", "colorMode", "recolor", "opacity", "offset", "midpoint"],
            Self::Add => &["offset", "color", "swatch", "tint", "opacity"],
            Self::Copy => &["index", "offset"],
            Self::Remove => &["index"],
            Self::SwapColors => &["index", "with"],
        }
    }

    fn parse(stop: &Value) -> Parsed<Self> {
        let Some(given) = stop.get("action") else { return Ok(Self::Edit) };
        let name = given.as_str().ok_or("`stop.action` must be a string")?;
        let found = Self::ALL.into_iter().find(|action| action.name() == name);
        found.ok_or_else(|| format!("`stop.action` must be edit|add|copy|remove|swapColors, got {name}"))
    }
}

/// The fields that every `stop` edit takes. [`super::resolve_link`] gives the last one.
const SHARED: [&str; 5] = ["action", "matching", "skipFreeform", "recolorFreeform", TINT_SOURCE];

/// Whether the edit `stop` gives another gradient each time it runs on its own result.
pub(super) fn builds_on_itself(stop: &Value) -> bool {
    !stop["offset"].is_null() || !stop["recolor"].is_null() || stop["action"].as_str().is_some_and(|name| name != StopAction::Edit.name())
}

/// Gives a stop or a point a new color from its own.
pub(in crate::cmd) type Recolor = fn(&Color) -> Color;

/// The function that `recolor` in `params` names. Errors call the param `name`.
pub(in crate::cmd) fn recolor_of(params: &Value, name: &str) -> Parsed<Option<Recolor>> {
    match params.get("recolor").map(Value::as_str) {
        None => Ok(None),
        Some(Some("invert")) => Ok(Some(Color::invert_keep_model)),
        Some(Some("complement")) => Ok(Some(Color::complement_keep_model)),
        Some(_) => Err(format!("`{name}` must be invert|complement")),
    }
}

/// A `stop` edit whose params have been checked.
pub(super) struct StopEdit<'a> {
    /// The params.
    stop: &'a Value,
    action: StopAction,
    /// The stop edited. An addition has none, and its number is not read.
    index: usize,
    /// The stop that `index` exchanges colors with.
    with: usize,
    pub(super) skip_freeform: bool,
    /// Whether the points of freeform art take the colors along its edited stops.
    pub(super) recolor_freeform: bool,
    color: Option<Color>,
    /// The global or spot swatch to link to. [`super::resolve_link`] leaves only the color of any other swatch.
    pub(super) swatch: Option<&'a str>,
    /// A percentage.
    tint: Option<f64>,
    mode: Option<&'a str>,
    recolor: Option<Recolor>,
    opacity: Option<f32>,
    offset: Option<f32>,
    midpoint: Option<f32>,
}

impl<'a> StopEdit<'a> {
    pub(super) fn parse(stop: &'a Value) -> Parsed<Self> {
        let fields = stop.as_object().ok_or("`stop` must be an object")?;
        let known = |key: &str| SHARED.contains(&key) || StopAction::ALL.iter().any(|action| action.fields().contains(&key));
        if let Some(key) = fields.keys().find(|key| !known(key)) {
            return Err(format!("unknown stop field `{key}`"));
        }
        let action = StopAction::parse(stop)?;
        let takes = |key: &str| SHARED.contains(&key) || action.fields().contains(&key);
        if let Some(key) = fields.keys().find(|key| !takes(key)) {
            return Err(format!("`stop.{key}` cannot be combined with `action` {}", action.name()));
        }
        let place = |key: &str| {
            let given = stop.get(key).and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok());
            given.ok_or_else(|| format!("`stop.{key}` must be a whole number"))
        };
        let index = if action == StopAction::Add { 0 } else { place("index")? };
        let with = if action == StopAction::SwapColors { place("with")? } else { index };
        let number = |key: &str, max: f64| {
            stop.get(key)
                .map(|v| {
                    let value = v.as_f64().filter(|v| v.is_finite()).ok_or_else(|| format!("`stop.{key}` must be a finite number"))?;
                    if !(0.0..=max).contains(&value) {
                        return Err(format!("`stop.{key}` must be between 0 and {max}"));
                    }
                    Ok(value)
                })
                .transpose()
        };
        let opacity = number("opacity", 100.0)?.map(|o| if o > 1.0 { o / 100.0 } else { o });
        let offset = number("offset", 1.0)?;
        let midpoint = number("midpoint", 1.0)?.map(|value| (value as f32).clamp(*MIDPOINT_RANGE.start(), *MIDPOINT_RANGE.end()));
        let tint = number("tint", 100.0)?;
        let swatch = stop.get("swatch").map(|v| v.as_str().ok_or("`stop.swatch` must be a string")).transpose()?;
        let color = stop.get("color").map(|v| color_value(v).ok_or("`stop.color` must be a valid color")).transpose()?;
        let mode = color_mode(stop)?;
        if mode.is_some() && (color.is_some() || swatch.is_some() || tint.is_some()) {
            return Err("`stop.colorMode` cannot be combined with color, swatch or tint".into());
        }
        let recolor = recolor_of(stop, "stop.recolor")?;
        if recolor.is_some() && (color.is_some() || swatch.is_some() || tint.is_some() || mode.is_some()) {
            return Err("`stop.recolor` cannot be combined with color, swatch, tint or colorMode".into());
        }
        if tint.is_some() && swatch.is_none() {
            return Err("`stop.tint` needs a swatch".into());
        }
        let recolors = color.is_some() || swatch.is_some() || mode.is_some() || recolor.is_some();
        let edits = recolors || opacity.is_some() || offset.is_some() || midpoint.is_some();
        match action {
            StopAction::Edit if !edits => return Err("`stop` needs color, swatch, colorMode, recolor, opacity, offset or midpoint".into()),
            StopAction::Add | StopAction::Copy if offset.is_none() => return Err(format!("`stop` with `action` {} needs offset", action.name())),
            StopAction::SwapColors if index == with => return Err("`stop.with` must be another stop than `stop.index`".into()),
            _ => {}
        }
        let switch = |key: &str| match stop.get(key) {
            None => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(format!("`stop.{key}` must be a bool")),
        };
        switch("matching")?;
        let skip_freeform = switch("skipFreeform")?;
        let recolor_freeform = switch("recolorFreeform")?;
        if skip_freeform && recolor_freeform {
            return Err("`stop.recolorFreeform` cannot be combined with skipFreeform".into());
        }
        let (opacity, offset) = (opacity.map(|o| o as f32), offset.map(|o| o as f32));
        Ok(Self { stop, action, index, with, skip_freeform, recolor_freeform, color, swatch, tint, mode, recolor, opacity, offset, midpoint })
    }

    /// The stops of `g` after the edit. Without the stop that the edit names, and when one of two stops is to be removed,
    /// they stay as they are.
    pub(super) fn stops(&self, g: &Gradient, cx: &EditContext) -> Vec<GradientStop> {
        let mut stops = g.stops.clone();
        let (mut index, mut with) = (Some(self.index), Some(self.with));
        if let Some(matcher) = cx.stops {
            let matches = matcher.matches(&stops);
            let at = |i: usize| matches.get(i).copied().flatten();
            (index, with) = (at(self.index), at(self.with));
            // After these edits a stop can have another index in each gradient.
            if self.offset.is_some() || self.action == StopAction::Remove {
                matcher.tag(&mut stops, &matches);
            }
        }
        let tag = cx.stops.map(StopMatcher::added).unwrap_or_default();
        let edited = match self.action {
            StopAction::Edit => index.and_then(|i| self.changed(&stops, i, cx)),
            StopAction::Add => self.offset.map(|to| add_stop(&stops, GradientStop { selection_tag: tag, ..self.new_stop(g, to, cx) }).0),
            StopAction::Copy => index.filter(|i| *i < stops.len()).zip(self.offset).map(|(i, to)| {
                let (mut copied, at) = duplicate_stop(&stops, i, to);
                copied[at].selection_tag = tag;
                copied
            }),
            StopAction::Remove => index.and_then(|i| remove_stop(&stops, i)),
            StopAction::SwapColors => index.zip(with).and_then(|(i, j)| swap_stop_colors(&stops, i, j)),
        };
        edited.unwrap_or(stops)
    }

    /// `stops` with the given fields on stop `i`; `None` without that stop.
    fn changed(&self, stops: &[GradientStop], i: usize, cx: &EditContext) -> Option<Vec<GradientStop>> {
        let old = stops.get(i)?;
        let mut next = old.clone();
        if let Some(color) = self.color {
            self.recolor(&mut next, color, stops, cx);
        }
        if let Some(mode) = self.mode {
            let converted = convert_color_mode(old.color, mode);
            if converted != old.color || old.swatch.is_some() {
                next.set_color(converted, None);
            }
        }
        if let Some(recolor) = self.recolor {
            next.set_color(recolor(&old.color), None);
        }
        if let Some(opacity) = self.opacity {
            next.opacity = opacity;
        }
        if let Some(midpoint) = self.midpoint.filter(|_| i + 1 < stops.len()) {
            next.midpoint = midpoint;
        }
        let to = self.offset.filter(|to| *to != old.offset);
        let mut edited = stops.to_vec();
        edited[i] = next;
        Some(match to {
            Some(to) => move_stop(&edited, i, to).0,
            None => edited,
        })
    }

    /// The stop that the edit adds to `g` at `offset`, in the color and opacity given or those that `g` shows there.
    fn new_stop(&self, g: &Gradient, offset: f32, cx: &EditContext) -> GradientStop {
        let mut stop = cx.shown_stop(g, offset);
        if let Some(color) = self.color {
            self.recolor(&mut stop, color, &g.stops, cx);
        }
        if let Some(opacity) = self.opacity {
            stop.opacity = opacity;
        }
        stop
    }

    /// Give `stop` the color `color` and the swatch link of the edit. The color is stored in the document's model, unless
    /// it is a swatch's or one of `stops` has it already.
    fn recolor(&self, stop: &mut GradientStop, color: Color, stops: &[GradientStop], cx: &EditContext) {
        let had = stops.iter().any(|stop| stop.color == color);
        let color = if self.swatch.is_some() || had { color } else { stored_color(cx.model, color) };
        let tint = (self.tint.unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) as f32;
        stop.set_color(color, self.swatch.map(|name| (name.to_owned(), tint)));
        stop.tints = tint_source(self.stop, color);
    }
}
