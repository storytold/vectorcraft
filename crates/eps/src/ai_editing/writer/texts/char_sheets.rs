//! The character styles of the text document (`/0 /5`), as the reader's `Texts::character_style` and
//! `Texts::character_style_defs` read them: [`Sheets`] whose attributes are in key 6, as a
//! character run's are.

use craft_geom::Point;
use serde_json::{Map, Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{CharStyle, Document, TextObject, TextRun, TextStyleDef};

use super::sheets::{Attributes, Sheets, StyleScales, copy, over, overlaid};
use super::{TextDoc, V, dict, link_key, within_reader};
use crate::import::NORMAL_CHAR_STYLE;

/// What the text document leaves out of the document's character styles.
pub(in crate::ai_editing) const CHARACTER_STYLES: &str = "attributes of character styles other than font, size, horizontal and vertical scale, tracking, baseline shift, solid fill, solid stroke and its weight, swatch links of their colors other than to spot colors, global process colors and Registration, and character styles without a name, with the name of an earlier one, with a name longer than 256 bytes or past the 4,095th are left out of the editing data for other apps";

/// The character styles of a document as the text document's sheets.
pub(super) struct CharSheets {
    pub(super) sheets: Sheets,
    /// The document has a Normal style that isn't the app's.
    own_normal: bool,
}

impl Default for CharSheets {
    fn default() -> Self {
        Self { sheets: normal(normal_attributes(), false), own_normal: false }
    }
}

impl CharSheets {
    /// Whether the document has character styles of its own: a named one, or a Normal that isn't
    /// the app's.
    pub(super) fn any(&self) -> bool {
        self.sheets.any() || self.own_normal
    }

    /// The sheet a run in the style named `style` names, and those of its attributes `features` the
    /// run keeps: the ones that differ from its style's, or all of them for a run in no style that
    /// is written.
    pub(super) fn run(&self, style: Option<&str>, features: V) -> (V, usize) {
        match (self.sheets.place(style), features) {
            (Some(at), V::Dict(mut d)) => {
                d.retain(|(k, v)| !self.sheets.gives(at, *k, v));
                (dict(d), at)
            }
            (_, features) => (features, 0),
        }
    }

    /// The sheets as the resources of the text document. A named one gives no sheet it is based on:
    /// type in it takes Normal's attributes for those it doesn't set all the same, while the reader
    /// would make a style based on Normal set Normal's too.
    pub(super) fn resources(&self) -> Vec<V> {
        self.sheets.resources(6, None)
    }
}

impl TextDoc {
    /// Write type in the character styles of `doc`, their lengths in the units of the canvas
    /// ([`StyleScales`]). Called before any type is written, once the swatch links of the styles'
    /// colors are looked at ([`in_styles`]).
    pub(in crate::ai_editing) fn set_char_styles(&mut self, doc: &Document) {
        let defs = &doc.char_styles;
        // The app's Normal size and stroke weight, in the units of the canvas.
        let mut start = normal_attributes();
        for (_, v) in start.iter_mut().filter(|(k, _)| matches!(k, 1 | 63)) {
            if let V::Small(r) = v {
                *r /= self.canvas_scale;
            }
        }
        if defs.is_empty() {
            self.char_sheets.sheets = normal(start, false);
            return;
        }
        let scales = StyleScales::of(doc, self.canvas_scale, true);
        let mut normals = defs.iter().filter(|d| d.name == NORMAL_CHAR_STYLE);
        let given = normals.next();
        let base = CharStyle::default();
        let (style, own, held) = given.map_or((base.clone(), vec![], true), |d| self.char_defined(&base, &d.attrs, scales.scale(&d.name)));
        // The font new type starts in is the first, whichever Normal has.
        self.font(&style);
        let mut sheets = normal(over(&start, &own), !held || normals.next().is_some());
        sheets.add(defs.iter().filter(|d| d.name != NORMAL_CHAR_STYLE), |d| {
            let (_, own, held) = self.char_defined(&style, &d.attrs, scales.scale(&d.name));
            (own, held)
        });
        self.char_sheets = CharSheets { sheets, own_normal: style != base };
        self.count_sheets(&self.char_sheets.resources());
    }

    /// Whether the document's character styles have something the text document leaves out
    /// ([`CHARACTER_STYLES`]).
    pub(in crate::ai_editing) fn loses_char_styles(&self) -> bool {
        self.char_sheets.sheets.lost
    }

    /// The character attributes of a style that sets `attrs` over `base` as the text document holds
    /// them, those it sets as its sheet writes them at `scale`, and whether it holds all of them. A
    /// style with a size, scale or other number the reader doesn't read sets nothing. An attribute
    /// whose value can't be read, and a gradient or pattern, isn't set.
    fn char_defined(&mut self, base: &CharStyle, attrs: &Map<String, Value>, scale: f64) -> (CharStyle, Attributes, bool) {
        let mut attrs = attrs.clone();
        let (mut style, mut held) = read(base, &attrs);
        if !held {
            attrs.retain(|k, v| read(base, &Map::from_iter([(k.clone(), v.clone())])).1);
        }
        held = held && all_known(&attrs);
        // Another font than `base`'s has none of its versions or Variable Font settings.
        if (&style.font_family, &style.font_style) != (&base.font_family, &base.font_style) {
            if !attrs.contains_key("font_version") {
                style.font_version = None;
            }
            if !attrs.contains_key("font_postscript") {
                style.font_postscript = None;
            }
            if !attrs.contains_key("fontAxes") {
                style.font_axes.clear();
            }
        }
        if !plain(&style.fill) {
            attrs.remove("fill");
            (style.fill, held) = (base.fill.clone(), false);
        }
        if !plain(&style.stroke) {
            attrs.remove("stroke");
            (style.stroke, held) = (base.stroke.clone(), false);
        }
        if !within_reader(&in_style(style.clone()), scale) {
            return (base.clone(), vec![], false);
        }
        // A color linked to a swatch is held without its link unless an art style holds that, and a
        // Lab color without one is written as RGB.
        let mut color = |p: &Paint| match p {
            Paint::Solid { color, .. } if link_key(p).is_none_or(|k| !matches!(self.links.get(&k), Some(Some(_)))) => {
                held &= !matches!(color, Color::Lab { .. });
                Paint::solid(*color)
            }
            other => other.clone(),
        };
        let kept = CharStyle {
            font_family: style.font_family.clone(),
            font_style: style.font_style.clone(),
            font_version: style.font_version.clone(),
            font_postscript: style.font_postscript.clone(),
            size: style.size,
            h_scale: style.h_scale,
            v_scale: style.v_scale,
            tracking: style.tracking.round(),
            baseline_shift: style.baseline_shift,
            fill: color(&style.fill),
            stroke: color(&style.stroke),
            // The reader gives a stroke's weight only with the stroke. Without one the weight draws
            // nothing, but a style that sets the weight alone gives it to stroked type.
            stroke_width: if style.stroke.is_none() && attrs.contains_key("stroke_width") && !attrs.contains_key("stroke") {
                CharStyle::default().stroke_width
            } else {
                style.stroke_width
            },
            ..CharStyle::default()
        };
        let sets_font = attrs.keys().any(|k| FONT.contains(&k.as_str()));
        held &= kept == style && (!sets_font || self.resolved.kept(&style));
        // The font record holds Variable Font settings, as a run's does.
        let written = CharStyle { font_axes: style.font_axes.clone(), ..kept.clone() };
        let V::Dict(mut own) = self.char_features(&written, scale) else { return (kept, vec![], false) };
        own.retain(|(k, _)| sets(&attrs, *k));
        (kept, own, held)
    }
}

/// Can a style's sheet hold paint `p`: a solid color or none? A pattern is placed in the document by
/// the type it paints, and a style has no place of its own (the reader takes none from a sheet).
fn plain(p: &Paint) -> bool {
    matches!(p, Paint::Solid { .. } | Paint::None)
}

/// A type object with a run in each of the styles `defs`: the colors whose swatch links are looked
/// at for them. Paint a sheet doesn't hold ([`plain`]) is left out, so that no pattern is defined for it.
pub(in crate::ai_editing) fn in_styles(defs: &[TextStyleDef]) -> TextObject {
    let run = |d: &TextStyleDef| {
        let mut style = read(&CharStyle::default(), &d.attrs).0;
        for p in [&mut style.fill, &mut style.stroke] {
            if !plain(p) {
                *p = Paint::None;
            }
        }
        TextRun::new(" ", style)
    };
    let mut t = in_style(CharStyle::default());
    t.runs = defs.iter().map(run).collect();
    t
}

fn in_style(style: CharStyle) -> TextObject {
    TextObject::point(Point::ZERO, " ", style)
}

/// The style `attrs` over `base`, and whether every attribute of it can be read.
fn read(base: &CharStyle, attrs: &Map<String, Value>) -> (CharStyle, bool) {
    match serde_json::to_value(base) {
        Ok(Value::Object(all)) => overlaid(base, &all, attrs, |v| serde_json::from_value(v).ok()),
        _ => (base.clone(), false),
    }
}

/// Whether every one of `attrs` is an attribute characters have. Reading passes over a name it
/// doesn't know whatever its value, and no attribute can be read from lists in lists.
fn all_known(attrs: &Map<String, Value>) -> bool {
    let Ok(Value::Object(all)) = serde_json::to_value(CharStyle::default()) else { return false };
    attrs.keys().filter(|k| !all.contains_key(*k)).all(|k| {
        let mut unreadable = all.clone();
        unreadable.insert(k.clone(), json!([[[]]]));
        serde_json::from_value::<CharStyle>(Value::Object(unreadable)).is_err()
    })
}

/// The Normal style's sheet, whose type has the attributes it writes.
fn normal(attributes: Attributes, lost: bool) -> Sheets {
    Sheets::normal(NORMAL_CHAR_STYLE, attributes.iter().map(copy).collect(), attributes, lost)
}

/// The attributes stories start from, which the app's Normal style has.
fn normal_attributes() -> Attributes {
    match TextDoc::normal_char() {
        V::Dict(d) => d,
        _ => vec![],
    }
}

/// The attributes that make up a style's font.
const FONT: [&str; 5] = ["font_family", "font_style", "font_version", "font_postscript", "fontAxes"];

/// Does a style that sets the attributes `attrs` write the text document's attribute `key`? Only
/// those the reader's catalog takes from a sheet are written: type in the style writes the others
/// itself.
fn sets(attrs: &Map<String, Value>, key: u32) -> bool {
    let names: &[&str] = match key {
        0 => &FONT,
        1 => &["size"],
        6 => &["h_scale"],
        7 => &["v_scale"],
        8 => &["tracking"],
        9 => &["baseline_shift"],
        53 | 56 => &["fill"],
        54 | 57 => &["stroke"],
        63 => &["stroke", "stroke_width"],
        _ => return false,
    };
    names.iter().any(|n| attrs.contains_key(*n))
}
