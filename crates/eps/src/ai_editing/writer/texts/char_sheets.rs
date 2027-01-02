//! The character styles of the text document (`/0 /5`), as the reader's `Texts::character_style` and
//! `Texts::character_style_defs` read them: [`Sheets`] whose attributes are in key 6, as a
//! character run's are.

use std::collections::HashMap;

use craft_geom::Point;
use serde_json::{Map, Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{CharStyle, Document, TextObject, TextRun, TextStyleDef};

use super::para_sheets::CHARACTERS;
use super::sheets::{Attributes, Sheets, StyleScales, copy, over, overlaid, resource, same, value};
use super::{TextDoc, V, clone_v, dict, held_char, link_key, open_type_entries, within_reader};
use crate::import::{NORMAL_CHAR_STYLE, OpenType};

/// What the text document leaves out of the document's character styles.
pub(in crate::ai_editing) const CHARACTER_STYLES: &str = "attributes of character styles other than font, size, leading, horizontal and vertical scale, tracking, baseline shift, rotation, kerning of 0 or Optical, languages the editing data has a number for, All Caps, Small Caps, Superscript and Subscript at the proportions of Document Setup, Standard Vertical Roman Alignment (except in the Normal style), Tate-chu-yoko, Insert Aki, underline, strikethrough, ligatures, contextual and stylistic alternates, swashes, titling alternates, ordinals, fractions, figure styles, solid fill and its overprint, solid stroke with its weight, cap, join, miter limit and overprint, swatch links of their colors other than to spot colors, global process colors and Registration, and character styles without a name, with the name of an earlier one, with a name longer than 256 bytes, past the 4,095th or, with their fonts, past the size the editing data has for styles are left out of the editing data for other apps";

/// The key of a character style's attributes in its sheet.
const ATTRIBUTES: u32 = 6;

/// The character styles of a document as the text document's sheets.
pub(super) struct CharSheets {
    pub(super) sheets: Sheets,
    /// The document has a Normal style that isn't the app's.
    own_normal: bool,
    /// Type in the Normal style, as its sheet holds it.
    normal: CharStyle,
    /// The character attributes that each paragraph style gives type, Normal's for those it doesn't
    /// set, by the place of its sheet ([`TextDoc::set_para_characters`]). Empty when no style
    /// written has any.
    given: Vec<Attributes>,
    /// The stroke weight that each paragraph style gives type without a stroke ([`weight`]), by the
    /// same places.
    weights: Vec<Option<V>>,
}

impl Default for CharSheets {
    fn default() -> Self {
        let (sheets, normal) = (normal(normal_attributes(), false), CharStyle::default());
        Self { sheets, own_normal: false, normal, given: vec![], weights: vec![] }
    }
}

impl CharSheets {
    /// Whether the document has character styles of its own: a named one, or a Normal that isn't
    /// the app's.
    pub(super) fn any(&self) -> bool {
        self.sheets.any() || self.own_normal
    }

    /// Do paragraph styles give type character attributes?
    pub(super) fn under_paragraphs(&self) -> bool {
        !self.given.is_empty()
    }

    fn given(&self, paragraph: usize, key: u32) -> Option<&V> {
        value(self.given.get(paragraph)?, key)
    }

    fn inherited(&self, place: Option<usize>, paragraph: usize, key: u32) -> Option<&V> {
        place.and_then(|at| self.sheets.own(at, key)).or_else(|| self.given(paragraph, key)).or_else(|| self.sheets.normal_value(key))
    }

    /// A run inherits a stroke when its character style, paragraph style, or Normal turns it on.
    /// The first sheet that sets the attribute determines whether the stroke is on.
    pub(super) fn inherits_stroke(&self, place: Option<usize>, paragraph: usize) -> bool {
        matches!(self.inherited(place, paragraph, 57), Some(V::Bool(true)))
    }

    /// The sheet a run in the style named `style` names in a paragraph whose sheet is at `paragraph`,
    /// and those of its attributes `features` the run keeps. The run has the attributes its style
    /// sets, then those its paragraph's style gives, then Normal's, and it keeps the ones that differ.
    /// One in no style that is written keeps those that Normal has too. An attribute that `features`
    /// leaves out as it is without a key ([`unset`]) is written where the run would have another value.
    /// So are the attributes of a stroke in a run without one, but for its weight where the run turns
    /// a stroke of its sheets off.
    pub(super) fn run(&self, style: Option<&str>, features: V, paragraph: usize) -> (V, usize) {
        let place = self.sheets.place(style);
        let at = place.unwrap_or(0);
        let V::Dict(mut d) = features else { return (features, at) };
        let given = |key: u32| self.given(paragraph, key);
        let has = |key: u32| self.inherited(place, paragraph, key);
        d.extend(unset(&d).into_iter().filter(|(k, v)| has(*k).is_some_and(|h| !same(h, v))));
        let mut own_weight = None;
        if !matches!(value(&d, 57), Some(V::Bool(true))) {
            own_weight = d.iter().position(|(k, _)| *k == 63).map(|i| d.remove(i).1);
            // At the values type without their keys has, the others need none.
            let unset = [(60, V::Bool(false)), (61, V::Int(0)), (62, V::Int(0)), (64, V::Small(10.0))];
            d.retain(|(k, v)| has(*k).is_some() || !unset.iter().any(|(key, value)| key == k && same(value, v)));
        }
        d.retain(|(k, v)| (place.is_none() && given(*k).is_none()) || has(*k).is_none_or(|h| !same(h, v)));
        if let Some(own) = own_weight {
            let of_style = place.and_then(|at| weight(|key| self.sheets.own(at, key)));
            let of_sheets = of_style.or_else(|| self.weights.get(paragraph)?.as_ref().map(clone_v));
            let differs = !same(of_sheets.as_ref().unwrap_or(&V::Small(0.0)), &own);
            // The reader takes no weight from attributes that turn the stroke off, or from sheets
            // under them.
            if of_sheets.is_some() || differs {
                d.retain(|(k, v)| *k != 57 || has(57).is_none_or(|h| !same(h, v)));
            }
            if differs && value(&d, 57).is_none() && matches!(own, V::Small(w) if (0.0..MAX_WEIGHT).contains(&w)) {
                d.push((63, own));
            }
        }
        d.sort_by_key(|(k, _)| *k);
        (dict(d), at)
    }

    /// The sheets as the resources of the text document. A named one gives no sheet it is based on:
    /// type in it takes Normal's attributes for those it doesn't set all the same.
    pub(super) fn resources(&self) -> Vec<V> {
        self.sheets.resources(ATTRIBUTES, None)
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
        let fonts = self.fonts.len();
        let (mut style, mut own, mut held) = given.map_or((base.clone(), vec![], true), |d| {
            let mut attrs = d.attrs.clone();
            // Normal's sheet always has a weight, so a stroke without one takes the weight type has.
            if attrs.contains_key("stroke") {
                attrs.entry("stroke_width").or_insert_with(|| json!(base.stroke_width));
            }
            self.char_defined(&base, &attrs, scales.scale(&d.name))
        });
        // Every Normal sheet has Standard Vertical Roman Alignment, where new type starts
        // ([`TextDoc::normal_char`]): the reader doesn't take it as the style's own.
        held &= !style.standard_vertical_roman;
        // Nor a weight without a stroke: its sheet turns the stroke off.
        if style.stroke.is_none() && own.iter().any(|(k, _)| *k == 63) {
            own.retain(|(k, _)| *k != 63);
            held &= style.stroke_width == 0.0;
        }
        // The font new type starts in is the first, whichever Normal has.
        self.font(&style);
        if !self.style_room(&resource(NORMAL_CHAR_STYLE, &over(&start, &own), ATTRIBUTES, None), fonts) {
            // Without room for Normal's font, Normal is the app's.
            (style, own, held) = (base.clone(), vec![], false);
            self.font(&style);
            self.style_room(&resource(NORMAL_CHAR_STYLE, &start, ATTRIBUTES, None), fonts);
        }
        let mut sheets = normal(over(&start, &own), !held || normals.next().is_some());
        sheets.add(defs.iter().filter(|d| d.name != NORMAL_CHAR_STYLE), |d| {
            let fonts = self.fonts.len();
            let (_, own, held) = self.char_defined(&style, &d.attrs, scales.scale(&d.name));
            self.style_room(&resource(&d.name, &own, ATTRIBUTES, None), fonts).then_some((own, held))
        });
        self.char_sheets = CharSheets { sheets, own_normal: style != base, normal: style, given: vec![], weights: vec![] };
    }

    /// Write the character attributes of the paragraph styles of `doc` in their sheets (key 32), as
    /// [`Self::set_char_styles`], which is called before, writes those of a character style: over the
    /// Normal character style's, and a named style's over the Normal paragraph style's too. Whether
    /// they are the first thing the paragraph styles lose ([`super::PARAGRAPH_STYLES`]).
    pub(in crate::ai_editing) fn set_para_characters(&mut self, doc: &Document) -> bool {
        if doc.para_styles.iter().all(|d| d.char_attrs.is_empty()) {
            return false;
        }
        let scales = StyleScales::of(doc, self.canvas_scale, false);
        // Of styles that share a name, the first is the one written.
        let mut defs: HashMap<&str, &TextStyleDef> = HashMap::new();
        for d in doc.para_styles.iter() {
            defs.entry(d.name.as_str()).or_insert(d);
        }
        let mut base = self.char_sheets.normal.clone();
        // The font new type starts in is the first.
        self.font(&base);
        let mut lost = false;
        let mut given: Vec<Attributes> = vec![];
        let mut weights: Vec<Option<V>> = vec![];
        for (at, name) in self.para_sheets.0.names().iter().enumerate() {
            let mut own = vec![];
            if let Some(d) = defs.get(name.as_str()).filter(|d| !d.char_attrs.is_empty()) {
                let fonts = self.fonts.len();
                let (style, set, held) = self.char_defined(&base, &d.char_attrs, scales.scale(name));
                let characters = || (CHARACTERS, dict(set.iter().map(copy).collect()));
                let room = self.style_room(&dict(vec![characters()]), fonts);
                // A font record sets both the family and the style, so one given alone also sets the inherited other.
                let fixes_font = d.char_attrs.contains_key("font_style") != d.char_attrs.contains_key("font_family");
                lost |= !held || !room || fixes_font;
                if room && !set.is_empty() {
                    self.para_sheets.0.give(at, characters());
                    own = set;
                    if at == 0 {
                        base = style;
                    }
                }
            }
            given.push(over(given.first().map_or(&[], Vec::as_slice), &own));
            weights.push(weight(|key| value(&own, key)).or_else(|| weights.first()?.as_ref().map(clone_v)));
        }
        if given.iter().all(Vec::is_empty) {
            given.clear();
        }
        self.char_sheets.sheets.under = given.iter().map(|g| g.iter().map(|(k, _)| *k).collect()).collect();
        self.char_sheets.given = given;
        self.char_sheets.weights = weights;
        let first = lost && !self.para_sheets.0.lost;
        self.para_sheets.0.lost |= lost;
        first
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
        let paints = [color(&style.fill), color(&style.stroke)];
        // Without a stroke, its attributes draw nothing, but the style gives them to type it doesn't
        // take the stroke from. Beside a stroke turned off only the weight 0 is written: the reader
        // takes any other for 0.
        let beside_none = style.stroke.is_none() && attrs.contains_key("stroke");
        if style.stroke.is_none() && !beside_none && !(0.0..MAX_WEIGHT).contains(&(style.stroke_width / scale)) {
            // One the reader takes for another weight.
            held &= attrs.remove("stroke_width").is_none();
        }
        let mut kept = held_char(&style, paints, None, self.scripts);
        // Key 12 holds one of the two: All Caps is read back without the small capitals.
        kept.small_caps = kept.small_caps.filter(|_| !kept.all_caps);
        // A language without a number gives way to Normal's.
        kept.language = kept.language.or_else(|| style.language.as_ref().and(base.language.clone()));
        // One of these the text document has no value for is left out, and type in the style follows
        // Normal's. One the style doesn't set gives way to the one it does that shares its key.
        let differs = [
            ("kerning", kept.kerning != style.kerning),
            ("opticalKerning", kept.optical_kerning != style.optical_kerning || kept.kerning != style.kerning),
            ("small_caps", kept.small_caps != style.small_caps),
            ("position", kept.position != style.position),
            ("standardVerticalRoman", kept.standard_vertical_roman != style.standard_vertical_roman),
            ("language", kept.language != style.language),
            ("akiLeft", kept.aki_left != style.aki_left),
            ("akiRight", kept.aki_right != style.aki_right),
            ("stroke_miter_limit", kept.stroke_miter_limit != style.stroke_miter_limit),
        ];
        let set = attrs.len();
        attrs.retain(|k, _| !differs.contains(&(k.as_str(), true)));
        let sets_font = attrs.keys().any(|k| FONT.contains(&k.as_str()));
        let rest = CharStyle {
            kerning: kept.kerning,
            optical_kerning: kept.optical_kerning,
            small_caps: kept.small_caps,
            position: kept.position,
            standard_vertical_roman: kept.standard_vertical_roman,
            language: kept.language.clone(),
            aki_left: kept.aki_left,
            aki_right: kept.aki_right,
            stroke_miter_limit: kept.stroke_miter_limit,
            features: kept.features.clone(),
            ..style.clone()
        };
        // OpenType features the text document has no key for are left out of those the style sets.
        held &= kept.features == style.features;
        held &= attrs.len() == set && kept == rest && (!sets_font || self.resolved.kept(&style));
        // The font record holds Variable Font settings, as a run's does. The reader takes none from
        // it, so they count as lost above, but a style over this one writes its font with them.
        kept.font_axes = style.font_axes.clone();
        let V::Dict(mut own) = self.char_features(&kept, false, scale) else { return (kept, vec![], false) };
        own.extend(unset(&own));
        own.retain(|(k, _)| sets(&attrs, *k) && (*k != 63 || !beside_none || style.stroke_width == 0.0));
        own.sort_by_key(|(k, _)| *k);
        (kept, own, held)
    }
}

/// The stroke weight that the attributes `value` gives by key give type without a stroke: none where
/// they turn the stroke off, as the reader's `Texts::character_style` takes it. `None`: they leave it
/// to those under them.
fn weight<'a>(value: impl Fn(u32) -> Option<&'a V>) -> Option<V> {
    if matches!(value(57), Some(V::Bool(false))) { Some(V::Small(0.0)) } else { value(63).map(clone_v) }
}

/// The attributes of a run or style with the attributes `features` that `TextDoc::char_features`
/// leaves out of them, at the values type without their keys has: upright (10), the font's own
/// kerning with proportional widths for East Asian type (11), Strikethrough and Underline off (15,
/// 16), the default OpenType settings (18 to 30), the default language, English: USA (38), no aki
/// added (49, 50) and Overprint Fill and Overprint Stroke off (59, 60).
pub(super) fn unset(features: &[(u32, V)]) -> Attributes {
    [(10, V::Small(0.0)), (11, V::Int(1)), (15, V::Int(0)), (16, V::Int(0)), (38, V::Int(0)), (49, V::Small(0.0)), (50, V::Small(0.0))]
        .into_iter()
        .chain([(59, V::Bool(false)), (60, V::Bool(false))])
        .chain(open_type_entries(OpenType::default()))
        .filter(|(k, _)| !features.iter().any(|(f, _)| f == k))
        .collect()
}

/// Can a style's sheet hold paint `p`: a solid color or none? A pattern is placed in the document by
/// the type it paints, and a style has no place of its own (the reader takes none from a sheet).
fn plain(p: &Paint) -> bool {
    matches!(p, Paint::Solid { .. } | Paint::None)
}

/// A type object with a run in each of the styles `defs`, whose character attributes are `attrs` of
/// them: the colors whose swatch links are looked at for them. Paint a sheet doesn't hold ([`plain`])
/// is left out, so that no pattern is defined for it.
pub(in crate::ai_editing) fn in_styles(defs: &[TextStyleDef], attrs: fn(&TextStyleDef) -> &Map<String, Value>) -> TextObject {
    let run = |d: &TextStyleDef| {
        let mut style = read(&CharStyle::default(), attrs(d)).0;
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

/// The reader takes a stroke weight of 10,000 or more, in units of the text document, as 1. One this
/// wide is written as that, to eight decimals.
pub(super) const MAX_WEIGHT: f64 = 1e4 - 5e-9;

/// Does a style that sets the attributes `attrs` write the text document's attribute `key`? Only
/// those the reader's catalog takes from a sheet are written: type in the style writes the others
/// itself.
fn sets(attrs: &Map<String, Value>, key: u32) -> bool {
    let names: &[&str] = match key {
        0 => &FONT,
        1 => &["size"],
        4 | 5 => &["leading"],
        6 => &["h_scale"],
        7 => &["v_scale"],
        8 => &["tracking"],
        9 => &["baseline_shift"],
        10 => &["rotation"],
        11 => &["kerning", "opticalKerning"],
        12 => &["all_caps", "small_caps"],
        13 => &["position"],
        15 => &["strikethrough"],
        16 => &["underline"],
        18 | 19 | 20 | 23 | 24 | 25 | 26 | 28 | 30 => &["features"],
        35 => &["tateChuYoko", "standardVerticalRoman"],
        38 => &["language"],
        49 => &["akiLeft"],
        50 => &["akiRight"],
        53 | 56 => &["fill"],
        54 | 57 => &["stroke"],
        59 => &["overprint_fill"],
        60 => &["overprint_stroke"],
        61 => &["stroke_cap"],
        62 => &["stroke_join"],
        63 => &["stroke_width"],
        64 => &["stroke_miter_limit"],
        _ => return false,
    };
    names.iter().any(|n| attrs.contains_key(*n))
}
