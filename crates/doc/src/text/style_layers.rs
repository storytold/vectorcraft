//! The layers a character's look is made of: `[Normal Character Style]`, the character attributes
//! of its paragraph's style ([`TextStyleDef::char_attrs`]), its own character style, then what the
//! character itself sets (its overrides).
//!
//! Every [`super::TextRun`] stores the finished look, so a change of a paragraph's style or of a
//! style's definition is written into the runs: [`TypeChanges`] tells an override from a value that
//! only follows the layers, and moves the second kind.

use std::collections::{BTreeSet, HashMap};

use serde_json::{Map, Value, json};
use vectorcraft_color::{Color, Paint};

use super::{CharAlign, CharStyle, NewTypeDefaults, TextObject, TextRun, TextStyleDef};
use crate::{Document, Shared};

/// The name of the character style every character is in when it has no other.
pub const NORMAL_CHAR: &str = "[Normal Character Style]";
/// The name of the paragraph style every paragraph is in when it has no other.
pub const NORMAL_PARA: &str = "[Normal Paragraph Style]";

/// Attributes of one character or of one file's type, which no style sets: a style that a file
/// gives one is read without it.
const NOT_STYLED: [&str; 4] = ["style_name", "glyphAlternate", "kerningBefore", "newType"];

/// The attribute that new type takes from the document where no style sets it.
const LANGUAGE: &str = "language";

/// The attributes that new type can be given a value of by neither a style nor a person
/// ([`CharStyle::new_type`], and the document's language).
pub const UNSTYLED: [&str; 2] = [LANGUAGE, "charAlign"];

impl NewTypeDefaults {
    /// The value of attribute `key`, one of [`UNSTYLED`], as a style holds it.
    fn get(&self, key: &str) -> Option<Value> {
        if key == LANGUAGE { self.language.map(|l| json!(l)) } else { self.char_align.filter(|_| key == UNSTYLED[1]).map(|a| json!(a)) }
    }
}

impl CharStyle {
    /// The value of attribute `key`, one of [`UNSTYLED`], as a style holds it: null for the default
    /// language.
    pub fn unstyled_attr(&self, key: &str) -> Value {
        if key == LANGUAGE { json!(self.language) } else { json!(self.char_align) }
    }

    /// Set attribute `key`, one of [`UNSTYLED`], to `v` as a style holds it. A value that does not
    /// read changes nothing.
    pub fn set_unstyled_attr(&mut self, key: &str, v: &Value) {
        if key == LANGUAGE {
            self.language = v.as_str().map(str::to_string);
        } else if let Ok(a) = serde_json::from_value(v.clone()) {
            self.char_align = a;
        }
    }

    /// Set the language, as a person does: it no longer follows a style.
    pub fn choose_language(&mut self, language: Option<String>) {
        self.language = language;
        self.new_type.language = None;
    }

    /// Set the Character Alignment, as a person does: it no longer follows a style.
    pub fn choose_char_align(&mut self, align: CharAlign) {
        self.char_align = align;
        self.new_type.char_align = None;
    }
}

impl TextObject {
    /// This type without the record of what it was made with ([`CharStyle::new_type`]), which is no
    /// part of its look, and with the runs joined that then look the same: what to compare to tell
    /// whether two objects look alike.
    pub fn without_new_type(&self) -> Self {
        self.without_new_type_joining(TextRun::continues)
    }

    /// This type without that record, with each run joined to the one before it where `joins`, given
    /// the run and the one before it, says so. The two must look the same.
    pub(crate) fn without_new_type_joining(&self, joins: fn(&TextRun, &TextRun) -> bool) -> Self {
        let mut text = self.clone();
        text.runs.clear();
        for same in self.runs.chunk_by(|before, r| joins(r, before)) {
            let Some(first) = same.first() else { continue };
            let style = CharStyle { new_type: NewTypeDefaults::default(), ..first.style.clone() };
            text.runs.push(TextRun { text: same.iter().map(|r| r.text.as_str()).collect(), style, inline: first.inline.clone() });
        }
        text
    }
}

/// The attributes that name a font, and those that only mean something in the font they were set for.
const FONT: [&str; 2] = ["font_family", "font_style"];
const FONT_SETTINGS: [&str; 3] = ["fontAxes", "font_postscript", "font_version"];

/// `st`, written over `before` by a style's `attrs`: when its font or style changed, it keeps none
/// of the old one's versions, PostScript names or Variable Font settings unless the style sets them.
pub fn font_change(before: &CharStyle, mut st: CharStyle, attrs: &Map<String, Value>) -> CharStyle {
    if st.font_family == before.font_family && st.font_style == before.font_style {
        return st;
    }
    if st.font_version.as_ref().is_some_and(|v| attrs.get("font_version") != Some(&json!(v))) {
        st.font_version = None;
    }
    if st.font_postscript.as_ref().is_some_and(|v| attrs.get("font_postscript") != Some(&json!(v))) {
        st.font_postscript = None;
    }
    if !st.font_axes.is_empty() && !attrs.get("fontAxes").is_some_and(|v| same_value(v, &json!(st.font_axes))) {
        st.font_axes.clear();
    }
    st
}

/// Give `st`, read back from the saved form of `cur` with other attributes, the opened file's font
/// that `cur` is set in, which the saved form leaves out. Type that changed to another font, version,
/// PostScript name or Variable Font settings is no longer set in it.
pub fn keep_file_font(cur: &CharStyle, st: &mut CharStyle) {
    let same_font = cur.font_family == st.font_family && cur.font_style == st.font_style && cur.font_postscript == st.font_postscript;
    if same_font && cur.font_version == st.font_version && cur.font_axes == st.font_axes {
        st.file_font_id = cur.file_font_id;
    }
}

/// Are `a` and `b` the same attribute value, with a whole number and a float of the same value (`2`
/// and `2.0`) the same at any depth? A file's style keeps its numbers as saved, while the
/// attributes of type and those the commands store are floats.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || ((x.is_f64() || y.is_f64()) && x.as_f64() == y.as_f64()),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_value(x, y)),
        (Value::Object(x), Value::Object(y)) => same_attrs(x, y),
        _ => a == b,
    }
}

/// Do `a` and `b` set the same attributes to the same values, `2` and `2.0` being the same?
pub fn same_attrs(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same_value(v, w)))
}

/// Whether the value `own` that type has for attribute `key` is the one its style gives, `given`,
/// `2` and `2.0` being the same; two missing ones are too. Dynamic Text's Block sets a leading as
/// the size plus the line gap, which can differ from the style's leading in the last bits.
pub fn same_attr(key: &str, own: Option<&Value>, given: Option<&Value>) -> bool {
    let number = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|_| key == "leading");
    match (own, given) {
        (Some(a), Some(b)) => same_value(a, b) || number(own).zip(number(given)).is_some_and(|(a, b)| (a - b).abs() < 1e-6),
        _ => own.is_none() && given.is_none(),
    }
}

/// The attributes of `st` as its saved form writes them: one at its default can be left out.
fn saved(st: &CharStyle) -> Map<String, Value> {
    match serde_json::to_value(st) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// `base` with a style's `attrs` over it. `base` as it is when they do not read.
fn write(base: &CharStyle, attrs: &Map<String, Value>) -> CharStyle {
    if attrs.is_empty() {
        return base.clone();
    }
    let mut m = saved(base);
    m.extend(attrs.iter().filter(|(k, _)| !NOT_STYLED.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())));
    match serde_json::from_value(Value::Object(m)) {
        Ok(st) => font_change(base, st, attrs),
        Err(_) => base.clone(),
    }
}

impl Document {
    /// The character attributes of type that no style gives any: the defaults, in the document's
    /// Normal fill ([`Document::normal_char_default_color`]).
    pub fn default_char_style(&self) -> CharStyle {
        CharStyle { fill: Paint::solid(self.normal_char_default_color.unwrap_or(Color::BLACK)), ..CharStyle::default() }
    }
}

/// The character and paragraph style definitions of a document, held apart from it so that its art
/// can change while they are read. The definitions are shared with the document, not copied.
#[derive(Clone)]
pub struct TypeStyles {
    chars: Shared<Vec<TextStyleDef>>,
    paras: Shared<Vec<TextStyleDef>>,
    default: CharStyle,
    /// The document's language, as a character stores it: new type is in it where no style sets one.
    language: Option<&'static str>,
}

impl TypeStyles {
    pub fn of(d: &Document) -> Self {
        let language = crate::setup::char_language(&d.setup.language).ok().flatten();
        Self { chars: d.char_styles.clone(), paras: d.para_styles.clone(), default: d.default_char_style(), language }
    }

    /// Styles held outside a document (a clipboard's), over the character attributes `default`.
    pub fn new(chars: &[TextStyleDef], paras: &[TextStyleDef], default: CharStyle) -> Self {
        Self { chars: chars.to_vec().into(), paras: paras.to_vec().into(), default, language: None }
    }

    /// Does any paragraph style set a character attribute? When none does, a paragraph's style has
    /// no part in the look of its characters.
    pub fn holds_chars(&self) -> bool {
        self.paras.iter().any(|s| !s.char_attrs.is_empty())
    }

    /// These styles with character style `name` defined by `attrs`.
    pub fn with_char(&self, name: &str, attrs: &Map<String, Value>) -> Self {
        let mut styles = self.clone();
        match styles.chars.iter_mut().find(|s| s.name == name) {
            Some(def) => def.attrs.clone_from(attrs),
            None => styles.chars.push(TextStyleDef::new(name, attrs.clone())),
        }
        styles
    }

    /// These styles with paragraph style `name` setting the character attributes `char_attrs`.
    pub fn with_para(&self, name: &str, char_attrs: &Map<String, Value>) -> Self {
        let mut styles = self.clone();
        match styles.paras.iter_mut().find(|s| s.name == name) {
            Some(def) => def.char_attrs.clone_from(char_attrs),
            None => styles.paras.push(TextStyleDef { name: name.to_string(), attrs: Map::new(), char_attrs: char_attrs.clone() }),
        }
        styles
    }

    /// The attributes character style `name` sets (`None`: `[Normal Character Style]`).
    fn char_def(&self, name: Option<&str>) -> Option<&Map<String, Value>> {
        let name = name.unwrap_or(NORMAL_CHAR);
        self.chars.iter().find(|s| s.name == name).map(|s| &s.attrs)
    }

    /// Does the character style `st` is in (never `[Normal Character Style]`) set attribute `key`?
    pub fn char_style_sets(&self, st: &CharStyle, key: &str) -> bool {
        st.style_name.as_deref().is_some_and(|n| self.char_def(Some(n)).is_some_and(|a| a.contains_key(key)))
    }

    /// The character attributes a paragraph in style `para` (`None`: `[Normal Paragraph Style]`)
    /// gives its characters: `[Normal Paragraph Style]`'s with the style's own over them.
    pub fn para_attrs(&self, para: Option<&str>) -> Map<String, Value> {
        let def = |name: &str| self.paras.iter().find(|s| s.name == name).map(|s| &s.char_attrs);
        let mut attrs = def(NORMAL_PARA).cloned().unwrap_or_default();
        if let Some(own) = para.filter(|n| *n != NORMAL_PARA).and_then(def) {
            // Another font keeps none of the first one's versions or Variable Font settings. The
            // first one is `[Normal Character Style]`'s where `[Normal Paragraph Style]` names none.
            if FONT.iter().any(|k| own.contains_key(*k)) && FONT_SETTINGS.iter().any(|k| attrs.contains_key(*k)) {
                let under = self.normal();
                let mut under = FONT.into_iter().zip([under.font_family, under.font_style]);
                if under.any(|(k, u)| own.get(k).is_some_and(|v| *attrs.get(k).unwrap_or(&json!(u)) != *v)) {
                    attrs.retain(|k, _| !FONT_SETTINGS.contains(&k.as_str()));
                }
            }
            attrs.extend(own.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        attrs.retain(|k, _| !NOT_STYLED.contains(&k.as_str()));
        attrs
    }

    /// The attributes that the styles over `[Normal Character Style]` set for a character in
    /// character style `name` in a paragraph in style `para`. That style gives the others.
    pub fn attrs_over_normal(&self, para: Option<&str>, name: Option<&str>) -> Map<String, Value> {
        let mut attrs = self.para_attrs(para);
        if let Some(own) = name.filter(|n| *n != NORMAL_CHAR).and_then(|n| self.char_def(Some(n))) {
            attrs.extend(own.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        attrs
    }

    /// The look of a character that sets nothing itself and has no character style, in a paragraph
    /// in style `para`: `[Normal Character Style]` with the paragraph style's character attributes
    /// over it.
    pub fn base(&self, para: Option<&str>) -> CharStyle {
        write(&self.normal(), &self.para_attrs(para))
    }

    /// `[Normal Character Style]` over the defaults.
    fn normal(&self) -> CharStyle {
        self.char_def(None).map_or_else(|| self.default.clone(), |a| write(&self.default, a))
    }

    /// The look character style `name` gives by itself: `[Normal Character Style]` with its own
    /// attributes over it, and nothing of a paragraph style.
    pub fn char_look(&self, name: &str) -> CharStyle {
        let normal = self.normal();
        self.char_def(Some(name)).map_or_else(|| normal.clone(), |a| write(&normal, a))
    }

    /// The look new type has without the character attributes of a paragraph style:
    /// `[Normal Character Style]`, in the document's language unless it sets one.
    pub fn new_type(&self) -> CharStyle {
        self.in_language(self.normal(), &Map::new())
    }

    /// [`Self::base`], in the document's language unless a style sets one.
    pub fn new_type_in(&self, para: Option<&str>) -> CharStyle {
        self.in_language(self.base(para), &self.para_attrs(para))
    }

    /// `st`, the look under the paragraph style attributes `para`, in the document's language unless
    /// a style sets one.
    fn in_language(&self, mut st: CharStyle, para: &Map<String, Value>) -> CharStyle {
        if self.unstyled_language(para, None).is_some() {
            st.language = self.language.map(str::to_string);
        }
        st
    }

    /// The document's language, when it is not the default and neither `[Normal Character Style]`,
    /// character style `name` nor a paragraph style's attributes `para` set a language. The default
    /// language in `[Normal Character Style]` leaves new type in the document's.
    fn unstyled_language(&self, para: &Map<String, Value>, name: Option<&str>) -> Option<Value> {
        self.language.filter(|_| self.leaves(para.contains_key(LANGUAGE), name, LANGUAGE)).map(|l| json!(l))
    }

    /// Do `[Normal Character Style]`, character style `name` and a paragraph's styles (`para_sets`:
    /// whether they set it) all leave attribute `key` unset? The default language in
    /// `[Normal Character Style]` counts as unset.
    fn leaves(&self, para_sets: bool, name: Option<&str>, key: &str) -> bool {
        let normal_sets = || self.char_def(None).and_then(|a| a.get(key)).is_some_and(|v| key != LANGUAGE || !v.is_null());
        !(para_sets || normal_sets() || name.and_then(|n| self.char_def(Some(n))).is_some_and(|a| a.contains_key(key)))
    }

    /// The value of attribute `key`, one of [`UNSTYLED`], that a character made with `made` in
    /// character style `name`, in a paragraph in style `para`, has while nobody sets it: the one it
    /// was made with, else the document's language. `None` where a style sets the attribute, and
    /// where only the default is left.
    pub fn unstyled(&self, para: Option<&str>, name: Option<&str>, key: &str, made: &NewTypeDefaults) -> Option<Value> {
        let value = made.get(key).or_else(|| self.language.filter(|_| key == LANGUAGE).map(|l| json!(l)))?;
        let sets = |n: &str| self.paras.iter().any(|s| s.name == n && s.char_attrs.contains_key(key));
        self.leaves(sets(NORMAL_PARA) || para.is_some_and(sets), name, key).then_some(value)
    }

    /// The document's language, when it is not the default and no style sets one for a character in
    /// character style `name` in a paragraph in style `para`: such a character in it follows its
    /// styles.
    pub fn document_language(&self, para: Option<&str>, name: Option<&str>) -> Option<&'static str> {
        self.unstyled_language(&self.para_attrs(para), name).and(self.language)
    }

    /// [`Self::base`] with character style `name` over it.
    pub fn layered(&self, para: Option<&str>, name: Option<&str>) -> CharStyle {
        let base = self.base(para);
        match name.and_then(|n| self.char_def(Some(n))) {
            Some(attrs) => write(&base, attrs),
            None => base,
        }
    }
}

/// What a change of paragraph style, or of a style's definition, gives the characters of one
/// character style.
struct Layers {
    /// Each attribute the old or the new paragraph style sets, and each of the [`FONT_SETTINGS`]
    /// that their fonts change: its value under the old layers and under the new ones (`None`: the
    /// default, which the saved form leaves out), and whether the character style sets it too, which
    /// then decides it.
    values: Vec<(String, Option<Value>, Option<Value>, bool)>,
    /// The document's language, when the old layers set none: a character in it follows them, as one
    /// in the default language does.
    old_language: Option<Value>,
    /// The attributes of [`UNSTYLED`] that the old and that the new layers leave unset: a character
    /// that has the value it was made with ([`CharStyle::new_type`]) follows the old ones, and gets
    /// that value back under the new ones.
    unset: [Vec<&'static str>; 2],
    /// The font ([`FONT`]) the old layers gave.
    old_font: [Option<Value>; 2],
    /// The font and the [`FONT_SETTINGS`] the new layers give.
    font: [Option<Value>; 2],
    settings: [Option<Value>; 3],
}

fn pick<const N: usize>(m: &Map<String, Value>, keys: [&str; N]) -> [Option<Value>; N] {
    keys.map(|k| m.get(k).cloned())
}

/// Characters moving from a paragraph style of `from` to one of `to`: the same style redefined, or
/// another style of the same document.
pub struct TypeChanges {
    from: TypeStyles,
    to: TypeStyles,
    /// By the old paragraph style, the new one and the character style.
    layers: HashMap<[Option<String>; 3], Layers>,
}

impl TypeChanges {
    pub fn new(from: TypeStyles, to: TypeStyles) -> Self {
        Self { from, to, layers: HashMap::new() }
    }

    /// Does any paragraph style, before or after, set a character attribute? Without one no
    /// character changes.
    pub fn holds_chars(&self) -> bool {
        self.from.holds_chars() || self.to.holds_chars()
    }

    /// `cur` after its paragraph went from style `from` to style `to` (`None`: `[Normal Paragraph
    /// Style]`): each attribute one of them sets takes the new layers' value where `cur` had the old
    /// layers' one. Its character style's attributes and its overrides stay. `None` when nothing
    /// changes.
    pub fn follow(&mut self, from: Option<&str>, to: Option<&str>, cur: &CharStyle) -> Option<CharStyle> {
        self.change(from, to, cur, false)
    }

    /// [`Self::follow`], with the overrides of the attributes the two paragraph styles set cleared.
    pub fn clear(&mut self, from: Option<&str>, to: Option<&str>, cur: &CharStyle) -> Option<CharStyle> {
        self.change(from, to, cur, true)
    }

    /// The leading (`None`: Auto) the layers gave `cur` in a paragraph in style `from`, when moving
    /// it to `to` can change its leading.
    pub fn old_leading(&mut self, from: Option<&str>, to: Option<&str>, cur: &CharStyle) -> Option<Option<f64>> {
        let (_, was, now, own) = self.layers(from, to, cur).values.iter().find(|v| v.0 == "leading")?;
        (!own && was != now).then(|| was.as_ref().and_then(Value::as_f64))
    }

    fn layers(&mut self, from: Option<&str>, to: Option<&str>, cur: &CharStyle) -> &Layers {
        let name = cur.style_name.as_deref();
        let key = [from, to, name].map(|n| n.map(str::to_string));
        let (old, new) = (&self.from, &self.to);
        self.layers.entry(key).or_insert_with(|| Layers::between(old, from, new, to, name))
    }

    fn change(&mut self, from: Option<&str>, to: Option<&str>, cur: &CharStyle, clear: bool) -> Option<CharStyle> {
        let layers = self.layers(from, to, cur);
        if layers.values.is_empty() {
            return None;
        }
        let mut m = saved(cur);
        let mut changed = false;
        let mut take = |m: &mut Map<String, Value>, settings: bool| {
            for (k, was, now, own) in layers.values.iter().filter(|v| FONT_SETTINGS.contains(&v.0.as_str()) == settings) {
                let has = m.get(k);
                let made = cur.new_type.get(k);
                let now = if made.is_some() && layers.leave(true, k) { &made } else { now };
                let follows = || !own && (same_attr(k, has, was.as_ref()) || layers.unstyled(k, has, made.as_ref()));
                if same_attr(k, has, now.as_ref()) || !(clear || follows()) {
                    continue;
                }
                set(m, k, now);
                changed = true;
            }
        };
        let had = pick(&m, FONT);
        take(&mut m, false);
        let font = pick(&m, FONT);
        let follows = font == layers.font;
        if font != had {
            // A new font has its own settings: the layers', when it is their font.
            for (k, v) in FONT_SETTINGS.into_iter().zip(&layers.settings) {
                set(&mut m, k, if follows { v } else { &None });
            }
        } else if follows && (clear || had == layers.old_font) {
            // A font the character sets itself keeps its own settings.
            take(&mut m, true);
        }
        let mut st: CharStyle = changed.then(|| serde_json::from_value(Value::Object(m)).ok()).flatten()?;
        keep_file_font(cur, &mut st);
        Some(st).filter(|st| st != cur)
    }
}

/// Write attribute `k` as `v`; `None` leaves it out, at its default.
fn set(m: &mut Map<String, Value>, k: &str, v: &Option<Value>) {
    match v {
        Some(v) => m.insert(k.to_string(), v.clone()),
        None => m.remove(k),
    };
}

impl Layers {
    fn between(old: &TypeStyles, from: Option<&str>, new: &TypeStyles, to: Option<&str>, name: Option<&str>) -> Self {
        let (was, now) = (old.para_attrs(from), new.para_attrs(to));
        let mut keys: BTreeSet<&str> = was.keys().chain(now.keys()).map(String::as_str).collect();
        if keys.is_empty() {
            let unset = [vec![], vec![]];
            return Self { values: vec![], old_language: None, unset, old_font: [None, None], font: [None, None], settings: [None, None, None] };
        }
        let left =
            |styles: &TypeStyles, para: &Map<String, Value>| UNSTYLED.into_iter().filter(|k| styles.leaves(para.contains_key(*k), name, k)).collect();
        let unset = [left(old, &was), left(new, &now)];
        let (a, mut b) = (saved(&old.layered(from, name)), saved(&new.layered(to, name)));
        let old_language = old.unstyled_language(&was, name);
        if let Some(l) = new.unstyled_language(&now, name) {
            b.insert(LANGUAGE.into(), l);
        }
        // A paragraph style's font alone can bring or drop the settings `[Normal Character Style]`
        // has for its own.
        keys.extend(FONT_SETTINGS.into_iter().filter(|k| a.get(*k) != b.get(*k)));
        let own = name.and_then(|n| new.char_def(Some(n)));
        let values =
            keys.into_iter().map(|k| (k.to_string(), a.get(k).cloned(), b.get(k).cloned(), own.is_some_and(|o| o.contains_key(k)))).collect();
        Self { values, old_language, unset, old_font: pick(&a, FONT), font: pick(&b, FONT), settings: pick(&b, FONT_SETTINGS) }
    }

    /// Do the old layers (`new`: the new ones) leave attribute `key`, one of [`UNSTYLED`], unset?
    fn leave(&self, new: bool, key: &str) -> bool {
        self.unset[usize::from(new)].contains(&key)
    }

    /// Is `has` the value of attribute `key` that a character made with the value `made` has while
    /// the old layers leave it unset?
    fn unstyled(&self, key: &str, has: Option<&Value>, made: Option<&Value>) -> bool {
        has.is_some() && ((key == LANGUAGE && has == self.old_language.as_ref()) || (has == made && self.leave(false, key)))
    }
}
