//! Character Styles and Paragraph Styles panels.
//!
//! A style is a named, partial set of attributes ([`TextStyleDef`]); text using it records the
//! name in `CharStyle::style_name` / `ParaStyle::style_name`. Applying a style sets its attributes
//! (Clear Overrides first resets to the Normal style). Redefining a style updates its users but keeps
//! their local overrides: an attribute changes only where it still had the old style's value, or,
//! for a font's version, PostScript name and settings, where the text changes to the style's font.
//! The Normal style lies under every other style of its kind, so a change of it also reaches text in
//! those, for the attributes they do not set.
//!
//! A paragraph style can also set character attributes. They lie over the Normal character style's
//! and under those of the character's own style and its overrides ([`TypeStyles`]), so applying a
//! paragraph style changes only the characters that follow the paragraph's old style.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use vectorcraft_color::{Color, Paint};
pub use vectorcraft_doc::text::{NORMAL_CHAR, NORMAL_PARA};
use vectorcraft_doc::text::{TypeChanges, TypeStyles, UNSTYLED, font_change, keep_file_font, same_attr, same_attrs};
use vectorcraft_doc::{
    CharStyle, Document, LabelStyles, Node, NodeId, NodeKind, ParaStyle, TabStop, TextObject, TextRun, TextStyleDef, TypeFragment,
};
pub(crate) use vectorcraft_flatten::families::{each_node_with_text_mut, each_text_mut};
use vectorcraft_text::edit::restyle_paragraphs;

use super::clipboard::resources::{Imported, import_text_styles};
use super::typecmd::{refresh_bounds, text_targets};
use super::{CommandSpec, Result, Run, Session, bad, has_doc, object_param, ok, recorded_index, recorded_switch_or, str_param};

/// What a style sets: a character style's character attributes or a paragraph style's paragraph
/// attributes in `attrs`, and the character attributes a paragraph style gives its characters in
/// `chars` (always empty for a character style).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleAttrs {
    pub attrs: Map<String, Value>,
    pub chars: Map<String, Value>,
}

impl StyleAttrs {
    pub(crate) fn def(self, name: impl Into<String>) -> TextStyleDef {
        TextStyleDef { name: name.into(), attrs: self.attrs, char_attrs: self.chars }
    }

    /// Is a character (`para`: paragraph) style that stores `self` already the style `style` gives,
    /// the character attributes of a paragraph style included ([`same_style`])?
    pub(crate) fn same(&self, para: bool, style: &Self) -> bool {
        same_style(para, &self.attrs, &style.attrs) && same_style(false, &self.chars, &style.chars)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Char,
    Para,
}

impl Kind {
    fn cmd(self, verb: &str) -> String {
        format!("{}.{verb}", if self == Kind::Char { "charStyle" } else { "paraStyle" })
    }
    fn normal(self) -> &'static str {
        if self == Kind::Char { NORMAL_CHAR } else { NORMAL_PARA }
    }
    fn defs(self, d: &Document) -> &Vec<TextStyleDef> {
        if self == Kind::Char { &d.char_styles } else { &d.para_styles }
    }
    fn defs_mut(self, d: &mut Document) -> &mut Vec<TextStyleDef> {
        if self == Kind::Char { &mut d.char_styles } else { &mut d.para_styles }
    }
    /// Attributes of style `name` (the Normal style is built in: empty unless redefined).
    fn attrs(self, d: &Document, name: &str) -> Option<Map<String, Value>> {
        match self.defs(d).iter().find(|s| s.name == name) {
            Some(s) => {
                let mut attrs = s.attrs.clone();
                if self == Kind::Para {
                    kinsoku_pair(&mut attrs);
                    mojikumi_pair(&mut attrs);
                }
                Some(attrs)
            }
            None if name == self.normal() => Some(Map::new()),
            None => None,
        }
    }
    /// [`Self::attrs`] with the character attributes of a paragraph style.
    fn style(self, d: &Document, name: &str) -> Option<StyleAttrs> {
        let attrs = self.attrs(d, name)?;
        let def = self.defs(d).iter().find(|s| self == Kind::Para && s.name == name);
        Some(StyleAttrs { attrs, chars: def.map(|s| s.char_attrs.clone()).unwrap_or_default() })
    }
}

/// The two keys of Kinsoku Set: a built-in set (`kinsoku`) and a custom set (`kinsoku_set`), which
/// goes with Hard.
const KINSOKU: [&str; 2] = ["kinsoku", "kinsoku_set"];
const MOJIKUMI: [&str; 2] = ["mojikumi", "mojikumi_set"];
const PARAGRAPH_SETS: [[&str; 2]; 2] = [KINSOKU, MOJIKUMI];

/// The key of the PostScript name an opened file gave a font ([`CharStyle::font_postscript`]).
const FONT_POSTSCRIPT: &str = "font_postscript";

/// The key of the values type was made with that neither a style nor a person set
/// ([`CharStyle::new_type`]), which belong to the type and never to a style.
const NEW_TYPE: &str = "newType";

/// The keys that name a font: its family and style.
const FONT: [&str; 2] = ["font_family", "font_style"];

/// The pattern that character attribute `key` (`fill` or `stroke`) of `attrs` paints with.
pub(crate) fn attr_pattern(attrs: &Map<String, Value>, key: &str) -> Option<String> {
    let paint = attrs.get(key).filter(|_| matches!(key, "fill" | "stroke"))?;
    match serde_json::from_value(paint.clone()) {
        Ok(vectorcraft_color::Paint::Pattern { pattern, .. }) => Some(pattern),
        _ => None,
    }
}

/// The keys of the attributes that go with one font, each with its value for none: the version, the
/// PostScript name and the Variable Font settings.
pub(crate) fn font_selectors() -> [(&'static str, Value); 3] {
    [("font_version", Value::Null), (FONT_POSTSCRIPT, Value::Null), ("fontAxes", json!({}))]
}

/// Paragraph style attributes `attrs` with Kinsoku Set as one attribute: one that gives only
/// `kinsoku` gets no custom set, and one that gives only `kinsoku_set` gets Hard beside it.
fn kinsoku_pair(attrs: &mut Map<String, Value>) {
    match (attrs.contains_key(KINSOKU[0]), attrs.contains_key(KINSOKU[1])) {
        (true, false) => {
            attrs.insert(KINSOKU[1].into(), Value::Null);
        }
        (false, true) => {
            attrs.insert(KINSOKU[0].into(), json!(vectorcraft_doc::Kinsoku::Hard));
        }
        _ => {}
    }
}

/// A preset and a custom Mojikumi set replace each other. A style with a custom set keeps its base
/// preset beside it, while a preset-only style clears the existing custom set when it is applied.
fn mojikumi_pair(attrs: &mut Map<String, Value>) {
    if let Some(set) = attrs.get(MOJIKUMI[1]) {
        if !attrs.contains_key(MOJIKUMI[0])
            && let Some(base) = set.get("base").cloned()
        {
            attrs.insert(MOJIKUMI[0].into(), base);
        }
    } else if attrs.contains_key(MOJIKUMI[0]) {
        attrs.insert(MOJIKUMI[1].into(), Value::Null);
    }
}

/// One command spec (the `cmd!` macro wants literals; these ids are built with `concat!`).
const fn spec(id: &'static str, label: &'static str, menu: &'static [&'static str], params: &'static str, run: Run, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled: has_doc, run, journal, schema: None }
}

macro_rules! style_cmds {
    ($kind:expr, $p:literal, $menu:literal, $what:literal, $fonts:literal, $bounds:literal, list: $list:literal, apply: $apply:literal, new: $new:literal, redefine: $redefine:literal, set: $set:literal) => {
        vec![
            spec(concat!($p, ".list"), concat!($what, " Styles"), &[], $list, |s, _| list(s, $kind), false),
            spec(
                concat!($p, ".new"),
                concat!("New ", $what, " Style"),
                &["Window", "Type", $menu],
                concat!("{name? (trimmed, as rename trims `to`), attrs?: {…} (default: selected text), id?, start?: byte, end?: byte, typeSelection?: bool = false (as text.setFormat)", $new, "} → {name}; a nonempty character range samples its first selected character; start alone keeps insertion affinity; paragraph styles sample start", $bounds),
                |s, p| new(s, p, $kind),
                true,
            ),
            spec(
                concat!($p, ".apply"),
                concat!("Apply ", $what, " Style"),
                &[],
                concat!("{name, clearOverrides?, ids?|id?, start?, end? (id with start and end: a Type tool range; character styles style it, paragraph styles apply to the paragraphs it touches), typeSelection?: bool = false (as text.setFormat)} → {count}", $apply),
                |s, p| apply(s, p, $kind),
                true,
            ),
            spec(
                concat!($p, ".redefine"),
                concat!("Redefine ", $what, " Style"),
                &["Window", "Type", $menu],
                concat!("{name, id?, start?: byte, end?: byte, typeSelection?: bool = false (as text.setFormat)", $redefine, "} from selected text; nonempty character ranges sample their first selected character, start alone keeps insertion affinity, paragraph styles sample start, with the character attributes of the text there ([Normal Paragraph Style] takes only those that differ from what [Normal Character Style] gives new type; charAlign, for a paragraph style, as text.create takes it: the alignment new type has where no style sets one, default the interface's); users keep their overrides", $fonts),
                |s, p| redefine(s, p, $kind),
                true,
            ),
            spec(
                concat!($p, ".setAttrs"),
                concat!($what, " Style Options"),
                &[],
                concat!("{name, ", $set, "} replace the style's attributes, each map as a whole: one left out of it is no longer set; users keep their overrides", $fonts, $bounds),
                |s, p| set_attrs(s, p, $kind),
                true,
            ),
            spec(
                concat!($p, ".duplicate"),
                concat!("Duplicate ", $what, " Style"),
                &["Window", "Type", $menu],
                "{name} → {name}",
                |s, p| duplicate(s, p, $kind),
                true,
            ),
            spec(concat!($p, ".rename"), concat!("Rename ", $what, " Style"), &[], "{name, to}", |s, p| rename(s, p, $kind), true),
            spec(
                concat!($p, ".delete"),
                concat!("Delete ", $what, " Style"),
                &["Window", "Type", $menu],
                "{name} | {names: [name…]} delete styles in one undo step (text keeps its look; never the Normal style)",
                |s, p| delete(s, p, $kind),
                true,
            ),
            spec(
                concat!($p, ".unused"),
                "Select All Unused",
                &["Window", "Type", $menu],
                "{} → {names: [the styles no text uses, in panel order; never the Normal style]} (the panel highlights them)",
                |s, _| unused(s, $kind),
                false,
            ),
            spec(
                concat!($p, ".load"),
                concat!("Load ", $what, " Styles…"),
                &["Window", "Type", $menu],
                LOAD_PARAMS,
                |s, p| load(s, p, &[$kind]),
                true,
            ),
        ]
    };
}

/// The largest document `charStyle.load`, `paraStyle.load` and `textStyle.loadAll` read, in bytes.
pub const MAX_LOAD_BYTES: usize = 64 << 20;

/// The params of `charStyle.load`, `paraStyle.load` and `textStyle.loadAll`.
const LOAD_PARAMS: &str = "{path? | data?: file text | dataBase64?, name?: file name (default: the path's)} copy the styles of this kind (textStyle.loadAll: character and paragraph styles) from a document VectorCraft opens (see document.formats; at most 64 MB) into this one, after its own, in one undo step, with the swatches and patterns they paint with, the symbols and brushes those patterns use, and the styles of either kind that type in those patterns and symbols is set in, as Paste brings those of pasted type (a global or spot color whose name this document gives another color is this document's). A style that is the same as the style here of its name, or of its name with a number (`Body 2`), isn't added again; any other is added under a free name (`Body 2`). The file's Normal styles aren't loaded, and a style whose attributes don't read or are out of the range charStyle.new or paraStyle.new takes, or whose name is empty, is skipped → {added: [names here], existing: [names already here], skipped: [names in the file]} (textStyle.loadAll: {charStyles: {…}, paraStyles: {…}}), warning?: as symbol.addFromLibrary; charStyle.load and paraStyle.load list only the styles of their own kind";

pub fn specs() -> Vec<CommandSpec> {
    let mut v = style_cmds!(
        Kind::Char,
        "charStyle",
        "Character Styles",
        "Character",
        "; text that changes to the style's font takes the font version, PostScript name and fontAxes the style gives, or those that Normal or the paragraph's style gives that font, in place of its own; a change of [Normal Character Style] also reaches text in the other character styles, for the attributes they do not set",
        "; changed numeric attrs: size 0.1..=1296 pt, explicit leading 0.1..=5000 pt, h/v scale 1..=10000%, baseline shift and Tate-chu-yoko offsets -1296..=1296 pt, tracking and kerning -1000..=10000, rotation -360..=360°, stroke miter limit 1..=500, Small Caps 1..=200%, finite stroke dashes and variable font axis settings",
        list: "{} → {styles: [{name, attrs, uses}]}",
        apply: "; a value the character style does not set stays, or with clearOverrides becomes what [Normal Character Style] and the paragraph's style give; [Normal Character Style] leaves the character attributes that the paragraph's style sets at that style's values",
        new: "",
        redefine: "",
        set: "attrs: {…}"
    );
    v.push(spec(
        "charStyle.edit",
        "Edit Character Style",
        &[],
        "{name, to, attrs: {…}} replace name and sparse attributes in one undo step; [Normal Character Style] takes only `to` equal to `name`; users keep local overrides; text that changes to the style's font takes the font version, PostScript name and fontAxes the style gives, or Normal's in the Normal style's font, in place of its own; a change of [Normal Character Style] also reaches text in the other character styles, for the attributes they do not set; changed numeric attrs: size 0.1..=1296 pt, explicit leading 0.1..=5000 pt, h/v scale 1..=10000%, baseline shift and Tate-chu-yoko offsets -1296..=1296 pt, tracking and kerning -1000..=10000, rotation -360..=360°, stroke miter limit 1..=500, Small Caps 1..=200%, finite stroke dashes and variable font axis settings",
        |s, p| edit_style(s, p, Kind::Char),
        true,
    ));
    v.extend(style_cmds!(
        Kind::Para,
        "paraStyle",
        "Paragraph Styles",
        "Paragraph",
        "; a change of [Normal Paragraph Style] also reaches paragraphs in the other paragraph styles, for the attributes they do not set",
        "; changed numeric attrs: indents, space_before and space_after -1296..=1296 pt; hyphenation words_longer_than 1..=25, after_first and before_last 1..=15, hyphen_limit 0..=25, zone 0..=1296 pt; justification word_spacing 0..=1000%, letter_spacing -100..=500%, glyph_scaling 50..=200% (each [min, desired, max] in order), auto_leading 0..=500%; changed tabs: at most 256 stops, each changed stop's position 0..=100000 pt and leader at most 8 characters, sorted by position keeping the first of stops at one position; charAttrs: the character attributes the style gives its paragraphs' characters, taken as charStyle.new takes attrs (new: the selected text's when neither is given, else none, with charAlign as paraStyle.redefine takes it; setAttrs: left out, the style keeps its own, and attrs can then be left out instead)",
        list: "{} → {styles: [{name, attrs, charAttrs, uses}]} (charAttrs: the character attributes the style gives its paragraphs' characters)",
        apply: "; characters take the style's charAttrs, over [Normal Character Style] and under their own character style, where they still had what their paragraph's old style gave them; with clearOverrides, every character attribute that the old or the new style sets becomes what the new style and the character's own style give",
        new: ", charAttrs?: {…}, charAlign?",
        redefine: ", charAlign?",
        set: "attrs?: {…}, charAttrs?: {…}"
    ));
    v.push(spec(
        "paraStyle.edit",
        "Edit Paragraph Style",
        &[],
        "{name, to, attrs?: {…}, charAttrs?: {…}} (at least one of the two; one left out keeps what the style has) replace name and sparse attributes, charAttrs those the style gives its paragraphs' characters, taken as charStyle.edit takes attrs, in one undo step; [Normal Paragraph Style] takes only `to` equal to `name`; users keep local overrides; a change of [Normal Paragraph Style] also reaches paragraphs in the other paragraph styles, for the attributes they do not set; changed numeric attrs: indents, space_before and space_after -1296..=1296 pt; hyphenation words_longer_than 1..=25, after_first and before_last 1..=15, hyphen_limit 0..=25, zone 0..=1296 pt; justification word_spacing 0..=1000%, letter_spacing -100..=500%, glyph_scaling 50..=200% (each [min, desired, max] in order), auto_leading 0..=500%; changed tabs: at most 256 stops, each changed stop's position 0..=100000 pt and leader at most 8 characters, sorted by position keeping the first of stops at one position",
        |s, p| edit_style(s, p, Kind::Para),
        true,
    ));
    v.push(spec("textStyle.loadAll", "Load All Styles…", &["Window", "Type"], LOAD_PARAMS, |s, p| load(s, p, &[Kind::Char, Kind::Para]), true));
    v
}

// ---------- attribute plumbing ----------

/// `v` as a JSON map with one key per attribute: Auto alignment, which files save as its
/// direction's alignment plus `justify_auto` (see `vectorcraft_doc::ParaStyle`), is `"justify":
/// "Auto"`, so a style's `justify` replaces it.
fn to_map<T: Serialize>(v: &T) -> Option<Map<String, Value>> {
    let Ok(Value::Object(mut m)) = serde_json::to_value(v) else { return None };
    if m.remove("justify_auto") == Some(Value::Bool(true)) {
        m.insert("justify".into(), Value::from("Auto"));
    }
    Some(m)
}

/// A style's attributes as a JSON map, without the style name.
fn to_attrs<T: Serialize>(v: &T) -> Map<String, Value> {
    let mut m = to_map(v).unwrap_or_default();
    m.remove("style_name");
    m.remove(NEW_TYPE);
    m
}

/// Every character attribute of `v` as a JSON map, without the style name: those the run's JSON
/// leaves out at their defaults (Auto leading and kerning, no OpenType features, Roman baseline
/// alignment…) are written out. A style captured from text sets them all; an attribute missing
/// from a style instead leaves the text's own value alone.
pub fn char_attrs(v: &CharStyle) -> Map<String, Value> {
    let mut m = to_attrs(v);
    // A chosen glyph belongs to one character, and the space before a line's first character to
    // where it stands (#5111), not to a reusable character style.
    m.remove("glyphAlternate");
    m.remove("kerningBefore");
    // The name an opened file gave the font belongs to that file's type, not to a character style.
    m.remove(FONT_POSTSCRIPT);
    for (k, x) in [
        ("font_version", json!(v.font_version)),
        ("fontAxes", json!(v.font_axes)),
        ("leading", json!(v.leading)),
        ("kerning", json!(v.kerning)),
        ("opticalKerning", json!(v.optical_kerning)),
        ("features", json!(v.features)),
        ("fill_opacity", json!(v.fill_opacity)),
        ("stroke_opacity", json!(v.stroke_opacity)),
        ("overprint_fill", json!(v.overprint_fill)),
        ("overprint_stroke", json!(v.overprint_stroke)),
        ("stroke_cap", json!(v.stroke_cap)),
        ("stroke_join", json!(v.stroke_join)),
        ("stroke_miter_limit", json!(v.stroke_miter_limit)),
        ("stroke_dash", json!(v.stroke_dash)),
        ("stroke_align", json!(v.stroke_align)),
        ("position", json!(v.position)),
        ("small_caps", json!(v.small_caps)),
        ("charAlign", json!(v.char_align)),
        ("charDirection", json!(v.char_direction)),
        ("kashidas", json!(v.kashidas)),
        ("proportionalMetrics", json!(v.proportional_metrics)),
        ("tateChuYoko", json!(v.tate_chu_yoko)),
        ("tcyUpDown", json!(v.tcy_up_down)),
        ("tcyLeftRight", json!(v.tcy_left_right)),
        ("warichu", json!(v.warichu)),
        ("warichuLines", json!(v.warichu_lines)),
        ("warichuGap", json!(v.warichu_gap)),
        ("warichuScale", json!(v.warichu_scale)),
        ("warichuAlign", json!(v.warichu_align)),
        ("warichuCharsBefore", json!(v.warichu_chars_before)),
        ("warichuCharsAfter", json!(v.warichu_chars_after)),
        ("akiLeft", json!(v.aki_left)),
        ("akiRight", json!(v.aki_right)),
        ("tsume", json!(v.tsume)),
        ("diacriticHorizontal", json!(v.diacritic_horizontal)),
        ("diacriticVertical", json!(v.diacritic_vertical)),
        ("standardVerticalRoman", json!(v.standard_vertical_roman)),
        ("noBreak", json!(v.no_break)),
        ("digits", json!(v.digits)),
        ("fontHeightReference", json!(v.font_height_reference)),
        ("language", json!(v.language)),
        ("glyphForm", json!(v.glyph_form)),
    ] {
        m.insert(k.into(), x);
    }
    m
}

/// [`char_attrs`] with the PostScript name an opened file gave the font, null for none: what a
/// run is compared with a style in, as an imported style can give that name.
pub fn char_run_attrs(v: &CharStyle) -> Map<String, Value> {
    let mut m = char_attrs(v);
    m.insert(FONT_POSTSCRIPT.into(), json!(v.font_postscript));
    m
}

/// Every paragraph attribute of `v` as a JSON map, without the style name: those the paragraph's
/// JSON leaves out at their defaults (the Hyphenation and Justification options, the Every-line Composer, no tab
/// stops, no list, Auto direction…) are written out, as [`char_attrs`] does for characters.
pub fn para_attrs(v: &ParaStyle) -> Map<String, Value> {
    v.style_attrs()
}

/// Every attribute name `T` reads, including those its JSON leaves out at their defaults (Auto
/// leading and kerning, no mojikumi…): the field names serde's derive hands `deserialize_struct`.
/// Not `justify_auto`, which [`to_map`] turns into `"justify": "Auto"`, nor [`NEW_TYPE`].
fn attr_names<T: DeserializeOwned>() -> Vec<&'static str> {
    use serde::de::{Error as _, Visitor, value::Error};

    struct Names<'a>(&'a mut &'static [&'static str]);
    impl<'de> serde::Deserializer<'de> for Names<'_> {
        type Error = Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> std::result::Result<V::Value, Error> {
            Err(Error::custom("not a struct"))
        }
        fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], _: V) -> std::result::Result<V::Value, Error> {
            *self.0 = fields;
            Err(Error::custom("field names only"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
            unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }

    let mut fields: &'static [&'static str] = &[];
    // Always an error: the probe only records the names.
    let _ = T::deserialize(Names(&mut fields));
    fields.iter().copied().filter(|&f| f != "justify_auto" && f != NEW_TYPE).collect()
}

/// `base` with `attrs` written over it (unknown or ill-typed attributes are an error).
pub(crate) fn with_attrs<T: Serialize + DeserializeOwned>(base: &T, attrs: &Map<String, Value>, cmd: &str) -> Result<T> {
    let mut m = to_attrs(base);
    if let Some(mut full) = to_map(base) {
        m.insert("style_name".into(), full.remove("style_name").unwrap_or(Value::Null));
        m.extend(full.remove(NEW_TYPE).map(|v| (NEW_TYPE.to_string(), v)));
    }
    let names = attr_names::<T>();
    for (k, v) in attrs {
        // Not only the keys `base` writes: those at their defaults (Auto leading…) are left out.
        if k == NEW_TYPE || (!m.contains_key(k) && !names.contains(&k.as_str())) {
            return Err(bad(cmd, format!("unknown attribute `{k}`")));
        }
        m.insert(k.clone(), v.clone());
    }
    serde_json::from_value(Value::Object(m)).map_err(|e| bad(cmd, e.to_string()))
}

/// Is a character (`para`: paragraph) style that stores the attributes `stored` already the style
/// `attrs` gives ([`same_attrs`])? One whose attributes do not read (a file's `6.0` for a count) is
/// not, so that `attrs` can take its place.
pub(crate) fn same_style(para: bool, stored: &Map<String, Value>, attrs: &Map<String, Value>) -> bool {
    let reads = || match para {
        true => with_attrs(&ParaStyle::default(), stored, "").is_ok(),
        false => with_attrs(&CharStyle::default(), stored, "").is_ok(),
    };
    stored == attrs || (same_attrs(stored, attrs) && reads())
}

/// [`StyleAttrs::same`] for the definitions of two styles, whatever their names.
pub(crate) fn same_def(para: bool, stored: &TextStyleDef, def: &TextStyleDef) -> bool {
    same_style(para, &stored.attrs, &def.attrs) && same_style(false, &stored.char_attrs, &def.char_attrs)
}

/// `cur` after its style changed from `old` to `new`: attributes still equal to the old style's
/// value (for one the old style does not set, the value of `old_base`, what the text had under
/// it) take the new value, and removed attributes return to `base`; overrides stay. `attrs`
/// lists every attribute of `cur` ([`char_run_attrs`], [`para_attrs`]), so one at its default
/// matches a style that sets the default. Unchanged if the style doesn't round-trip through JSON.
fn restyle<T: Serialize + DeserializeOwned + Clone>(
    cur: &T,
    attrs: fn(&T) -> Map<String, Value>,
    old: &Map<String, Value>,
    new: &Map<String, Value>,
    base: &Map<String, Value>,
    old_base: &Map<String, Value>,
) -> T {
    // Starts from every key `cur` writes, so values no style sets (a glyph choice) are kept.
    let Some(mut m) = to_map(cur) else { return cur.clone() };
    m.extend(attrs(cur));
    let pair = |m: &Map<String, Value>, keys: [&str; 2]| keys.map(|k| m.get(k).cloned());
    let own = PARAGRAPH_SETS.map(|keys| pair(&m, keys));
    let (own_font, own_postscript) = (FONT.map(|k| m.get(k).cloned()), m.get(FONT_POSTSCRIPT).cloned());
    let own_selectors = font_selectors().map(|(k, _)| m.get(k).cloned());
    for (k, v) in new {
        if same_attr(k, m.get(k), old.get(k).or_else(|| old_base.get(k))) {
            m.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in old {
        if !new.contains_key(k)
            && same_attr(k, m.get(k), Some(v))
            && let Some(base_value) = base.get(k)
        {
            m.insert(k.clone(), base_value.clone());
        }
    }
    let font = FONT.map(|k| m.get(k).cloned());
    let followed = own_font == FONT.map(|k| old.get(k).or_else(|| old_base.get(k)).cloned());
    let fits = font == FONT.map(|k| new.get(k).or_else(|| base.get(k)).cloned());
    // A run that goes to the new style's font takes that font's selectors, the base's where the
    // style gives none: its own went with the font it had. A run in another font does not take
    // the base's.
    for ((k, none), own) in font_selectors().into_iter().zip(own_selectors) {
        if fits && font != own_font {
            if let Some(v) = new.get(k).or_else(|| base.get(k)) {
                m.insert(k.into(), v.clone());
            }
        } else if !fits && !new.contains_key(k) && same_attr(k, own.as_ref(), old.get(k)) {
            // Also one the old style gave with the base's own value.
            m.insert(k.into(), none);
        }
    }
    // A font's PostScript name goes with that font: only a run in the old style's font, or one that
    // goes to the new style's, takes the new one's. Another run keeps its own name while the style
    // gives one and its font stays.
    let takes = fits && (followed || font != own_font);
    if new.contains_key(FONT_POSTSCRIPT) && m.get(FONT_POSTSCRIPT) != own_postscript.as_ref() && !takes {
        let kept = own_postscript.filter(|_| font == own_font);
        m.insert(FONT_POSTSCRIPT.into(), kept.unwrap_or(Value::Null));
    }
    // A paragraph's preset and custom set change together, unless the paragraph overrides its style.
    for (keys, own) in PARAGRAPH_SETS.into_iter().zip(own) {
        let has = |m: &Map<String, Value>| keys.iter().any(|&k| m.contains_key(k));
        if !has(old) && !has(new) {
            continue;
        }
        let was = if has(old) { old } else { old_base };
        let follows = keys.iter().zip(&own).all(|(&k, own)| same_attr(k, own.as_ref(), was.get(k)));
        let to = if !follows {
            own
        } else if has(new) {
            pair(new, keys)
        } else {
            pair(base, keys)
        };
        for (k, v) in keys.into_iter().zip(to) {
            match v {
                Some(v) => m.insert(k.to_string(), v),
                None => m.remove(k),
            };
        }
    }
    serde_json::from_value(Value::Object(m)).unwrap_or_else(|_| cur.clone())
}

/// For area type with Block on, the line gap and the smallest leading (in text space) that Block
/// sets the leading of a line from: its size with the gap, or the smallest.
fn block_leading(t: &TextObject) -> Option<(f64, f64)> {
    if !(t.dynamic_text && matches!(t.kind, vectorcraft_doc::TextKind::Area { .. })) {
        return None;
    }
    super::typecmd::block_fit_metrics(t).map(|(points, gap, _)| (gap / points, super::typecmd::BLOCK_SIZES.0 / points))
}

/// Did Block (`block`: [`block_leading`]) set the leading of `st`, rather than its styles?
fn generated_leading(st: &CharStyle, block: Option<(f64, f64)>) -> bool {
    block.is_some_and(|(gap, minimum)| st.leading == Some((st.size + gap).max(minimum)))
}

/// Under a style (`attrs`) in another font, text does not have what the styles under it (`under`)
/// give their own font: a version, a PostScript name and Variable Font settings.
fn without_other_font(mut under: Map<String, Value>, attrs: &Map<String, Value>) -> Map<String, Value> {
    if FONT.iter().any(|k| attrs.get(*k).is_some_and(|v| under.get(*k) != Some(v))) {
        for (k, none) in font_selectors() {
            under.insert(k.into(), none);
        }
    }
    under
}

/// A run's `cur` after its character style changed from `old` to `new` ([`restyle`]), and whether
/// that gave it another leading. `given` is what text following the new definition has: `new` over
/// `base`.
fn restyle_run(cur: &CharStyle, block: Option<(f64, f64)>, [old, new, base, old_base, given]: [&Map<String, Value>; 5]) -> (CharStyle, bool) {
    let mut st = cur.clone();
    // The old definition stands in only for a leading generated by Block. A leading it does not set
    // is the one the text had under it.
    if !same_attr("leading", old.get("leading"), new.get("leading"))
        && generated_leading(cur, block)
        && let Some(v) = old.get("leading").or_else(|| old_base.get("leading"))
        && let Ok(l) = serde_json::from_value::<Option<f64>>(v.clone())
    {
        st.leading = l;
    }
    let styled = restyle(&st, char_run_attrs, old, new, base, old_base);
    // Text that ends up in another font takes only what the definition itself gives.
    let fits = [&styled.font_family, &styled.font_style] == FONT.map(|k| given.get(k).and_then(Value::as_str).unwrap_or_default());
    let mut next = font_change(&st, styled, if fits { given } else { new });
    keep_file_font(cur, &mut next);
    let leading = next.leading != st.leading;
    (next, leading)
}

/// [`restyle_run`] for a run in a paragraph in style `para`, whose language and Character Alignment
/// also follow the styles where no style and no person set them ([`follow_unstyled`]).
fn restyle_styled(
    styles: [&TypeStyles; 2],
    para: Option<&str>,
    cur: &CharStyle,
    block: Option<(f64, f64)>,
    maps: [&Map<String, Value>; 5],
) -> (CharStyle, bool) {
    let (mut next, leading) = restyle_run(cur, block, maps);
    follow_unstyled(&mut next, cur, para, styles, maps);
    (next, leading)
}

/// Give `next`, which [`restyle_run`] made of `cur` with `maps`, the language and Character Alignment
/// of `cur`'s styles where `cur` has them from no style and no person ([`TypeStyles::unstyled`]) under
/// the styles `was`, and those values back where no style of `now` sets the attribute anymore. A run
/// keeps its own when neither set of styles sets the attribute. The default language that the new
/// definition names replaces another one that the old definition gave.
fn follow_unstyled(next: &mut CharStyle, cur: &CharStyle, para: Option<&str>, [was, now]: [&TypeStyles; 2], maps: [&Map<String, Value>; 5]) {
    let [old, new, base, old_base, _] = maps;
    for key in UNSTYLED {
        let [had, gets] = [was, now].map(|s| s.unstyled(para, cur.style_name.as_deref(), key, &cur.new_type));
        if had.is_some() == gets.is_some() {
            continue;
        }
        let had = had.or_else(|| old.get(key).or_else(|| old_base.get(key)).cloned());
        let gets = new.get(key).cloned().or(gets).or_else(|| base.get(key).cloned());
        if let Some(v) = gets
            && same_attr(key, Some(&cur.unstyled_attr(key)), had.as_ref())
        {
            next.set_unstyled_attr(key, &v);
        }
    }
}

/// Give `st`, which applying a character style made of `cur`, the language and Character Alignment
/// `cur` was made with, or the document's language ([`TypeStyles::unstyled`]), where that changed the
/// attribute (`replaced`) and no style sets it. Text in the default language that no style of `cur`
/// gave it stays in it: it follows its styles as text in the document's language does.
fn restore_unstyled(st: &mut CharStyle, cur: &CharStyle, styles: &TypeStyles, para: Option<&str>, replaced: impl Fn(&str) -> bool) {
    st.new_type = cur.new_type;
    for key in UNSTYLED.into_iter().filter(|k| replaced(k)) {
        if let Some(v) = styles.unstyled(para, st.style_name.as_deref(), key, &cur.new_type) {
            st.set_unstyled_attr(key, &v);
            if key == UNSTYLED[0] && in_unstyled_default_language(cur, styles, para) {
                st.language = None;
            }
        }
    }
}

/// Is `cur`, in a paragraph in style `para`, in the default language with no style that gives a
/// language, though it was not made with another one?
fn in_unstyled_default_language(cur: &CharStyle, styles: &TypeStyles, para: Option<&str>) -> bool {
    cur.language.is_none()
        && cur.new_type.language.is_none()
        && styles.unstyled(para, cur.style_name.as_deref(), UNSTYLED[0], &cur.new_type).is_some()
}

/// A paragraph's old style and its new one (`None`: `[Normal Paragraph Style]`).
type StyleMove = (Option<String>, Option<String>);

/// Give the characters of the paragraphs of `t` that change style (`moves`, by paragraph) what the
/// new ones set ([`TypeChanges::follow`], or [`TypeChanges::clear`] with `clear`). Returns whether a
/// character changed, and the first one that got another leading.
fn restyle_chars(t: &mut TextObject, changes: &mut TypeChanges, clear: bool, moves: &[Option<StyleMove>]) -> (bool, Option<usize>) {
    if !changes.holds_chars() {
        return (false, None);
    }
    let block = block_leading(t);
    let mut leading_at = None;
    let changed = restyle_paragraphs(
        &mut t.runs,
        0,
        usize::MAX,
        |i| moves.get(i).and_then(Option::as_ref),
        |at, to, cur| {
            let (from, to) = to.map(|(a, b)| (a.as_deref(), b.as_deref()))?;
            let mut st = cur.clone();
            if generated_leading(cur, block)
                && let Some(l) = changes.old_leading(from, to, cur)
            {
                st.leading = l;
            }
            let next = if clear { changes.clear(from, to, &st) } else { changes.follow(from, to, &st) }?;
            if next.leading != st.leading {
                leading_at.get_or_insert(at);
            }
            Some(next)
        },
    );
    (changed, leading_at)
}

/// Give the characters of the paragraphs `paras` of `t` what paragraph style `to` sets where they
/// follow the style they are in ([`TypeChanges::follow`]), before those paragraphs are put in `to`.
/// For a graph label, `label` supplies the document styles used to temporarily place its gradients
/// as each paragraph's style places them.
/// Returns the first character that got another leading.
pub(crate) fn follow_paragraph_style(
    t: &mut TextObject,
    changes: &mut TypeChanges,
    paras: std::ops::Range<usize>,
    to: &Option<String>,
    label: Option<&TypeStyles>,
) -> Option<usize> {
    if !changes.holds_chars() {
        return None;
    }
    let moves: Vec<Option<StyleMove>> =
        para_names(t).into_iter().enumerate().map(|(i, from)| paras.contains(&i).then(|| (from, to.clone()))).collect();
    let mut follow = |t: &mut TextObject| restyle_chars(t, changes, false, &moves).1;
    if let Some(styles) = label { with_label_gradients_placed(styles, &para_names(t), t, follow) } else { follow(t) }
}

/// The style name of each paragraph of `t`.
fn para_names(t: &TextObject) -> Vec<Option<String>> {
    (0..t.paragraph_count()).map(|i| t.para_at(i).style_name.clone()).collect()
}

#[cfg(test)]
use vectorcraft_flatten::testing::PASSES;

fn text_mut(d: &mut Document, id: NodeId) -> Option<&mut vectorcraft_doc::TextObject> {
    match d.node_mut(id).map(|n| &mut n.kind) {
        Some(NodeKind::Text(t)) => Some(t),
        _ => None,
    }
}

/// How many runs (char) or paragraphs (para) use each style, by style name (`None`: the Normal
/// style). Type in the art (opacity masks included), symbols, graph designs, pattern tiles and the
/// art of brushes counts.
fn uses(d: &Document, kind: Kind) -> std::collections::HashMap<Option<String>, usize> {
    uses_where(d, kind, |_, _, _| true)
}

/// [`uses`] of the runs that `include_run` takes, given the type object, the run and the index of
/// the paragraph the run starts in.
fn uses_where(
    d: &Document,
    kind: Kind,
    include_run: impl Fn(&TextObject, &vectorcraft_doc::TextRun, usize) -> bool,
) -> std::collections::HashMap<Option<String>, usize> {
    let mut n = std::collections::HashMap::new();
    let mut count = |name: &Option<String>| *n.entry(name.clone()).or_insert(0) += 1;
    let brushes = vectorcraft_brush::library(d);
    let trees = d.layers.iter().map(|l| &**l).chain(d.symbols.iter().map(|s| &*s.art)).chain(d.graph_designs.iter().map(|g| &*g.art));
    let trees = trees.chain(d.patterns.iter().flat_map(|p| p.art.iter().map(|a| &**a))).chain(brushes.iter().flat_map(|b| b.art()));
    for tree in trees {
        vectorcraft_doc::swatches::walk_with_masks(tree, &mut |node| {
            if let NodeKind::Text(t) = &node.kind {
                match kind {
                    Kind::Char => {
                        let mut para = 0;
                        for r in &t.runs {
                            if include_run(t, r, para) {
                                count(&r.style.style_name);
                            }
                            para += r.text.matches('\n').count();
                        }
                    }
                    Kind::Para => (0..t.paragraph_count()).for_each(|i| count(&t.para_at(i).style_name)),
                }
            }
        });
    }
    n
}

/// Whether any stored character run uses the supplied implicit Normal fill, which neither its
/// character style nor the style of its paragraph gives it.
pub(crate) fn has_implicit_character_fill(d: &Document, color: Option<vectorcraft_color::Color>) -> bool {
    if Kind::Char.attrs(d, NORMAL_CHAR).is_some_and(|attrs| attrs.contains_key("fill")) {
        return false;
    }
    let explicit_styles: std::collections::HashSet<_> =
        d.char_styles.iter().filter(|style| style.attrs.contains_key("fill")).map(|style| style.name.as_str()).collect();
    let fill = vectorcraft_color::Paint::solid(color.unwrap_or(vectorcraft_color::Color::BLACK));
    let filled = |para: Option<&str>| {
        d.para_styles.iter().any(|s| (s.name == NORMAL_PARA || Some(s.name.as_str()) == para) && s.char_attrs.contains_key("fill"))
    };
    !uses_where(d, Kind::Char, |t, run, para| {
        run.inline.is_none()
            && run.style.fill == fill
            && run.style.style_name.as_deref().is_none_or(|name| !explicit_styles.contains(name))
            // A break at the run's end is in the paragraph before it.
            && (0..run.text.split_inclusive('\n').count().max(1)).any(|i| !filled(t.para_at(para + i).style_name.as_deref()))
    })
    .is_empty()
}

/// How many runs (char) or paragraphs (para) use `name` (see [`uses`]).
fn uses_of(uses: &std::collections::HashMap<Option<String>, usize>, kind: Kind, name: &str) -> usize {
    uses.get(&(name != kind.normal()).then(|| name.to_string())).copied().unwrap_or(0)
}

/// `new` over `base`: what text that follows a definition of `new` has.
fn given_over(base: &Map<String, Value>, new: &Map<String, Value>) -> Map<String, Value> {
    let mut given = base.clone();
    given.extend(new.clone());
    given
}

/// What [`restyle_run`] takes for the runs of one look: the attributes of the changed style before
/// and after that reach them, what lies under those after and before, and what following text has.
type RunLayer = [Map<String, Value>; 5];

/// What tells the runs of one [`RunLayer`] apart from others: the paragraph's style, the character
/// style over Normal and the text's font.
type RunLook = (Option<String>, Option<String>, [String; 2]);

/// What a changed character style gives type under the character attributes of paragraph styles and,
/// when it is `[Normal Character Style]`, type in the other character styles: the attributes that
/// the styles over Normal leave out.
struct RunLayers<'a> {
    /// The styles with the changed one as it was and as it is.
    was: &'a TypeStyles,
    now: &'a TypeStyles,
    /// The attributes the changed style sets, before and after.
    old: &'a Map<String, Value>,
    new: &'a Map<String, Value>,
    /// Is the changed style `[Normal Character Style]`?
    normal: bool,
    /// `None`: the change does not reach such text.
    layers: HashMap<RunLook, Option<RunLayer>>,
}

impl RunLayers<'_> {
    /// The layer of `cur` in a paragraph in style `para`. `cur` is in the changed style, unless that
    /// is `[Normal Character Style]`.
    fn of(&mut self, para: Option<&str>, cur: &CharStyle) -> Option<&RunLayer> {
        let (was, now, old, new, normal) = (self.was, self.now, self.old, self.new, self.normal);
        let name = cur.style_name.clone().filter(|n| normal && n != NORMAL_CHAR);
        let own_font = [&cur.font_family, &cur.font_style].map(|v| v.to_string());
        let layer = self.layers.entry((para.map(str::to_string), name, own_font)).or_insert_with_key(|(para, name, own_font)| {
            let (para, name) = (para.as_deref(), name.as_deref());
            let (mut old, mut new) = (old.clone(), new.clone());
            let [base, old_base] = [now, was].map(|s| char_run_attrs(&s.layered(para, name)));
            if normal {
                let over = now.attrs_over_normal(para, name);
                for (attrs, look) in [(&mut old, &old_base), (&mut new, &base)] {
                    attrs.retain(|k, _| !over.contains_key(k));
                    // Normal's settings of its font are not those of the font a style over it gives.
                    for (k, _) in font_selectors() {
                        if let (Some(v), Some(given)) = (attrs.get_mut(k), look.get(k)) {
                            v.clone_from(given);
                        }
                    }
                }
                // Whether the settings of `[Normal Paragraph Style]` reach a style that names a font
                // follows the font Normal gives too. Text in a font of its own does not take them.
                let font = |look: &Map<String, Value>| FONT.map(|k| look.get(k).and_then(Value::as_str).map(str::to_string));
                if name.is_some() && font(&old_base) != own_font.clone().map(Some) {
                    for (k, _) in font_selectors() {
                        old.remove(k);
                        new.remove(k);
                    }
                }
                if font(&old_base) == font(&base) && font(&base) == own_font.clone().map(Some) {
                    for (k, _) in font_selectors() {
                        if let (Some(was), Some(now)) = (old_base.get(k), base.get(k))
                            && was != now
                        {
                            old.insert(k.into(), was.clone());
                            new.insert(k.into(), now.clone());
                        }
                    }
                }
                if old == new {
                    return None;
                }
            }
            let (base, old_base) = (without_other_font(base, &new), without_other_font(old_base, &old));
            let given = given_over(&base, &new);
            Some([old, new, base, old_base, given])
        });
        layer.as_ref()
    }
}

/// The attributes of `defs`, two definitions of `[Normal Paragraph Style]`, that each other paragraph
/// style of `d` leaves out, by the style's name.
fn left_to_normal_para(d: &Document, defs: [&Map<String, Value>; 2]) -> HashMap<String, [Map<String, Value>; 2]> {
    let mut left = HashMap::new();
    for style in d.para_styles.iter().filter(|s| s.name != NORMAL_PARA) {
        left.entry(style.name.clone()).or_insert_with(|| {
            let mut own = style.attrs.clone();
            kinsoku_pair(&mut own);
            mojikumi_pair(&mut own);
            defs.map(|attrs| attrs.iter().filter(|(k, _)| !own.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())).collect())
        });
    }
    left
}

/// Update every user of `name` from `old` to `new` attributes (overrides kept), in one pass over the
/// document's type and the formats its graphs keep for their labels. When `name` is the Normal style,
/// type in the other styles follows it for the attributes those leave out. The definition already
/// holds `new`, under `name` or a new name.
fn update_users(d: &mut Document, kind: Kind, name: &str, old: &StyleAttrs, new: &StyleAttrs) -> Result<()> {
    let styles = TypeStyles::of(d);
    let painted = |style: &StyleAttrs| ["fill", "stroke"].into_iter().any(|k| style.attrs.contains_key(k) || style.chars.contains_key(k));
    let paints = painted(old) || painted(new);
    let (was, now) = match kind {
        Kind::Char => (styles.with_char(name, &old.attrs), styles.with_char(name, &new.attrs)),
        Kind::Para => (styles.with_para(name, &old.chars), styles.with_para(name, &new.chars)),
    };
    // The characters of its paragraphs change only when a paragraph style's character attributes do.
    let mut chars = (kind == Kind::Para && old.chars != new.chars).then(|| TypeChanges::new(was.clone(), now.clone()));
    let (old, new) = (&old.attrs, &new.attrs);
    let target = (name != kind.normal()).then_some(name.to_string());
    let mut layers = RunLayers { was: &was, now: &now, old, new, normal: target.is_none(), layers: HashMap::new() };
    // Do the paragraphs in the other styles follow, and what those styles leave to Normal.
    let others = kind == Kind::Para && target.is_none() && old != new;
    let left = if others { left_to_normal_para(d, [old, new]) } else { HashMap::new() };
    let normal = kind.attrs(d, kind.normal()).unwrap_or_default();
    // What the text had under the old definition where it sets nothing: Normal's (its old
    // definition when Normal is the style redefined) over the defaults.
    let old_normal = if target.is_none() { old } else { &normal };
    let char_default = d.default_char_style();
    let over_defaults = |attrs: &Map<String, Value>| -> Result<Map<String, Value>> {
        Ok(match kind {
            Kind::Char => char_run_attrs(&with_attrs(&char_default, attrs, &kind.cmd("edit"))?),
            Kind::Para => para_attrs(&with_attrs(&ParaStyle::default(), attrs, &kind.cmd("edit"))?),
        })
    };
    let (mut base, mut old_base) = (over_defaults(&normal)?, over_defaults(old_normal)?);
    if kind == Kind::Char {
        (base, old_base) = (without_other_font(base, new), without_other_font(old_base, old));
    }
    let given = given_over(&base, new);
    // Whether the attributes of `t` were set again, and its first character that got another leading.
    let mut update = |t: &mut TextObject| {
        let mut changed = false;
        // The first character whose leading the new definition changed.
        let mut leading_at = None;
        match kind {
            Kind::Char if now.holds_chars() => {
                let (block, names) = (block_leading(t), para_names(t));
                changed = restyle_paragraphs(
                    &mut t.runs,
                    0,
                    usize::MAX,
                    |i| names.get(i),
                    |at, para, cur| {
                        if target.is_some() && cur.style_name != target {
                            return None;
                        }
                        let para = (*para)?;
                        let layer = layers.of(para.as_deref(), cur)?;
                        let (st, leading) = restyle_styled([&was, &now], para.as_deref(), cur, block, layer.each_ref());
                        if leading {
                            leading_at.get_or_insert(at);
                        }
                        Some(st)
                    },
                );
            }
            Kind::Char => {
                let block = block_leading(t);
                let mut off = 0;
                for r in &mut t.runs {
                    let user = r.style.style_name == target;
                    let layer = if user {
                        Some([old, new, &base, &old_base, &given])
                    } else if target.is_none() {
                        layers.of(None, &r.style).map(|l| l.each_ref())
                    } else {
                        None
                    };
                    if let Some(layer) = layer {
                        let (st, leading) = restyle_styled([&was, &now], None, &r.style, block, layer);
                        changed |= user || st != r.style;
                        r.style = st;
                        if leading {
                            leading_at.get_or_insert(off);
                        }
                    }
                    off += r.text.len();
                }
            }
            Kind::Para => {
                for pa in t.para_styles_mut() {
                    let user = pa.style_name == target;
                    if user || others {
                        let [old, new] = pa.style_name.as_ref().and_then(|n| left.get(n)).map_or([old, new], |l| l.each_ref());
                        let st = restyle(pa, para_attrs, old, new, &base, &old_base);
                        changed |= user || st != *pa;
                        *pa = st;
                    }
                }
                if let Some(changes) = &mut chars {
                    // Every paragraph is in [Normal Paragraph Style] under its own style.
                    let moves: Vec<Option<StyleMove>> =
                        para_names(t).into_iter().map(|n| (target.is_none() || n == target).then(|| (n.clone(), n))).collect();
                    let (restyled, at) = restyle_chars(t, changes, false, &moves);
                    changed |= restyled;
                    leading_at = at;
                }
            }
        }
        (changed, leading_at)
    };
    let mode = d.color_mode;
    // The labels of the graphs passed so far, which come after their graph, and the pies whose legend labels take black
    // or white by the wedge after the edit.
    let (mut labels, mut picking) = (HashSet::new(), HashSet::new());
    each_node_with_text_mut(d, &mut |n| {
        if n.extras().graph.is_some() {
            if paints {
                labels.extend(super::graph::labels_of(n));
            }
            if update_graph_labels(n, [&was, &now], mode, paints, &mut update) {
                picking.insert(n.id);
            }
        }
        if let NodeKind::Text(t) = &mut n.kind {
            let updated = if labels.contains(&n.id) { with_label_gradients_placed(&was, &para_names(t), t, &mut update) } else { update(t) };
            // With Block on, a leading the new definition gives goes to the frame's line gap.
            match updated {
                (true, Some(at)) => super::typecmd::refresh_with_given_leading(t, at),
                (true, None) => refresh_bounds(t),
                (false, _) => {}
            }
        }
        Ok(())
    })?;
    if !picking.is_empty() {
        each_node_with_text_mut(d, &mut |n| {
            if picking.contains(&n.id) {
                super::graph::set_label_contrast(n, mode);
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Run `update`, an edit of a style that takes the styles from `was` to `now`, on what graph `n` keeps for its labels, so
/// that they follow when the graph is drawn again too. `paints`: the style sets a fill or stroke before or after the
/// edit. The white legend labels of a pie that picks their fill turn black first where the edit changes the fill the
/// styles give them, so that they follow it. Returns whether the pie then draws them in black or white by the wedge
/// ([`super::graph::set_label_contrast`]).
fn update_graph_labels<R>(
    n: &mut Node,
    [was, now]: [&TypeStyles; 2],
    mode: vectorcraft_doc::ColorMode,
    paints: bool,
    update: &mut impl FnMut(&mut TextObject) -> R,
) -> bool {
    let Some(before) = n.extras().graph.as_deref().map(|g| LegendFill::of(&g.label_styles)) else { return false };
    let [old, new] = [was, now].map(|styles| if paints { LegendFill::given(styles, before.para.as_deref(), before.name.as_deref()) } else { None });
    let given = new.as_ref().filter(|_| old != new);
    let picked = n.extras().graph.as_deref().is_some_and(vectorcraft_doc::GraphSpec::picks_legend_fill);
    if picked && old != new {
        super::graph::drop_label_contrast(n, mode);
    }
    let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) else { return false };
    super::graph::update_kept_labels(g, mode, given, &mut |t| {
        with_label_gradients_placed(was, &para_names(t), t, &mut *update);
    });
    if paints && !picked {
        before.settle(&mut g.label_styles, was, now, None);
    }
    paints && g.picks_legend_fill() && (!picked || old != new)
}

/// Change the style name of every run (char) or paragraph (para) in the document's type, and those
/// that graphs keep for their labels.
fn each_style_name_mut(d: &mut Document, kind: Kind, f: &mut impl FnMut(&mut Option<String>)) -> Result<()> {
    each_node_with_text_mut(d, &mut |n| {
        if let Some(g) = n.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
            let l = &mut g.label_styles;
            match kind {
                Kind::Char => [&mut l.values, &mut l.categories, &mut l.legend].into_iter().flatten().for_each(|st| f(&mut st.style_name)),
                Kind::Para => super::kinsokusets::label_paras(l).for_each(|pa| f(&mut pa.style_name)),
            }
        }
        if let NodeKind::Text(t) = &mut n.kind {
            match kind {
                Kind::Char => t.runs.iter_mut().for_each(|r| f(&mut r.style.style_name)),
                Kind::Para => t.para_styles_mut().for_each(|pa| f(&mut pa.style_name)),
            }
        }
        Ok(())
    })
}

/// The selected text's attributes: the first selected character for a nonempty range,
/// the insertion style at a lone `start`, or the first selected text object's first run.
/// Paragraph capture always samples the paragraph at `start`, with the character attributes of the
/// text there ([`paragraph_chars`]). An `id` that isn't an object id is an error under the `verb`
/// command of `kind`.
fn selection_attrs(s: &Session, p: &Value, kind: Kind, verb: &str) -> Result<Option<StyleAttrs>> {
    selection_attrs_as(s, p, kind, verb, char_attrs, new_type_align(s, p, kind, verb)?)
}

/// The Character Alignment new type has where no style sets one, for a paragraph style made from
/// type: `charAlign` of `p`, else the interface's. `None` when `[Normal Character Style]` sets it,
/// and for a character style.
fn new_type_align(s: &Session, p: &Value, kind: Kind, verb: &str) -> Result<Option<vectorcraft_doc::CharAlign>> {
    if kind == Kind::Char || Kind::Char.attrs(&s.doc()?.doc, NORMAL_CHAR).is_some_and(|a| a.contains_key("charAlign")) {
        return Ok(None);
    }
    let given = super::textedit::char_align_param(p, &kind.cmd(verb))?;
    Ok(Some(given.unwrap_or_else(|| super::create::interface_char_align(s))))
}

/// [`selection_attrs`] with a character's attributes read by `char_map`. `align`: the Character
/// Alignment new type has where no style sets one.
fn selection_attrs_as(
    s: &Session,
    p: &Value,
    kind: Kind,
    verb: &str,
    char_map: fn(&CharStyle) -> Map<String, Value>,
    align: Option<vectorcraft_doc::CharAlign>,
) -> Result<Option<StyleAttrs>> {
    let d = &s.doc()?.doc;
    let cmd = kind.cmd(verb);
    let at = recorded_index(p, "start", &cmd)?.unwrap_or(0);
    let end = recorded_index(p, "end", &cmd)?;
    let id = object_param(p, "id", &cmd)?.or_else(|| selected_sample(s));
    let Some(NodeKind::Text(t)) = id.and_then(|i| d.node(i)).map(|n| &n.kind) else { return Ok(None) };
    Ok(Some(match kind {
        Kind::Char => {
            let style = match end {
                Some(end) => vectorcraft_text::edit::insertion_style(&t.runs, at.min(end), at.max(end)),
                None => vectorcraft_text::edit::insertion_style(&t.runs, at, at),
            };
            StyleAttrs { attrs: char_map(&style), chars: Map::new() }
        }
        // The paragraph at `start`, without the number its list gives that paragraph alone.
        Kind::Para => {
            let mut para = t.para_at(t.paragraphs_in(at, at).start).clone();
            if let Some(l) = para.list.as_mut() {
                l.start = None;
            }
            let (styles, name) = (TypeStyles::of(d), para.style_name.as_deref());
            // As `super::create::new_type_style` and `new_type_alignment` give new type them.
            let without = || {
                let (mut st, given) = (styles.new_type_in(name), styles.para_attrs(name));
                if st.language.is_none() && !given.contains_key("language") {
                    st.language = super::create::new_type_language(s);
                }
                if let Some(a) = align.filter(|_| !given.contains_key("charAlign")) {
                    st.char_align = a;
                }
                st
            };
            let chars = paragraph_chars(&styles, t, (at, end), without, char_map);
            StyleAttrs { attrs: para_attrs(&para), chars }
        }
    }))
}

/// The first selected text object that style capture samples when no `id` is given.
pub(super) fn selected_sample(s: &Session) -> Option<NodeId> {
    text_targets(s, &json!({}), "").ok().and_then(|ids| ids.first().copied())
}

/// The character attributes that a paragraph style made from the text of `t` at `at` gives its
/// characters: those of the first character of `at..end` when it holds any, else of the character
/// before `at`, or of the first one when `at` starts a paragraph. An empty last paragraph gives those
/// of type typed in it ([`vectorcraft_text::edit::typed_style`]). An `end` before `at` leaves `at`
/// where it is, as the paragraph's attributes are those at `at`. An attribute that the character's
/// own style sets stays with that style, so it takes the value it has without it in that paragraph,
/// that of `without`. `char_map` reads a character's attributes.
fn paragraph_chars(
    styles: &TypeStyles,
    t: &TextObject,
    (at, end): (usize, Option<usize>),
    without: impl FnOnce() -> CharStyle,
    char_map: fn(&CharStyle) -> Map<String, Value>,
) -> Map<String, Value> {
    let text = t.plain_text();
    let end = end.unwrap_or(at);
    let at = vectorcraft_text::edit::floor_char(&text, at);
    let starts = at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n');
    let style = if starts && at < text.len() {
        vectorcraft_text::edit::insertion_style(&t.runs, at, end.max(at + 1))
    } else {
        // An empty last paragraph has no character of its own: it has the look type typed in it takes.
        vectorcraft_text::edit::typed_style(t, at, end.max(at), || styles.clone())
    };
    let mut attrs = char_map(&style);
    if style.style_name.is_none() {
        return attrs;
    }
    let own = |k: &str| styles.char_style_sets(&style, k);
    let face = own("font_family") || own("font_style");
    for (k, v) in char_map(&without()) {
        // A version, a PostScript name and Variable Font settings are those of the face.
        if own(&k) || (face && matches!(k.as_str(), "font_family" | "font_style" | "font_version" | "fontAxes" | FONT_POSTSCRIPT)) {
            attrs.insert(k, v);
        }
    }
    attrs
}

/// The selected text's character (`para`: paragraph, with the character attributes of its text)
/// attributes, every one of them: what a library keeps of a text style. `None` without text
/// selected.
pub(crate) fn selected_style_attrs(s: &Session, para: bool) -> Result<Option<StyleAttrs>> {
    selection_attrs(s, &json!({}), if para { Kind::Para } else { Kind::Char }, "new")
}

/// The attributes `charStyle.new` (`para`: `paraStyle.new`) would give a style made now from
/// `target` (its `id`, `start` and `end`; empty for the selected objects). `None` without text
/// there.
pub fn target_style_attrs(s: &Session, target: &Value, para: bool) -> Option<StyleAttrs> {
    selection_attrs(s, target, if para { Kind::Para } else { Kind::Char }, "new").ok().flatten()
}

/// The attributes a new character or paragraph style receives when no text is selected.
pub fn default_new_style_attrs(s: &Session, para: bool) -> StyleAttrs {
    StyleAttrs { attrs: new_style_attrs(s, if para { Kind::Para } else { Kind::Char }), chars: Map::new() }
}

/// Whether the document has a character (`para`: paragraph) style `name`, and its attributes.
pub(crate) fn style_attrs(d: &Document, para: bool, name: &str) -> Option<Map<String, Value>> {
    if para { Kind::Para } else { Kind::Char }.attrs(d, name)
}

/// [`style_attrs`] with the character attributes of a paragraph style.
pub(crate) fn style_definition(d: &Document, para: bool, name: &str) -> Option<StyleAttrs> {
    if para { Kind::Para } else { Kind::Char }.style(d, name)
}

/// `[Normal Character Style]` in `d`: the defaults, with whatever a redefinition gave it (font,
/// size, fill…). New type starts in that style ([Character and paragraph styles](https://helpx.adobe.com/illustrator/using/character-paragraph-styles.html):
/// every character is in it by default; [FAQs on fonts](https://helpx.adobe.com/illustrator/using/fonts-faq.html)
/// and [Change the default font](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/change-the-default-font-in-illustrator.html):
/// new type's defaults, its font included, are changed by editing it), so it takes this style's
/// font and fill, not the current fill left from the last shape (#7975). Attributes that don't
/// pass its checks leave the defaults. The character attributes of a redefined
/// `[Normal Paragraph Style]`, which new type is in too, lie over them.
pub(crate) fn normal_char_style(d: &Document) -> CharStyle {
    let styles = TypeStyles::of(d);
    if styles.holds_chars() {
        return styles.base(None);
    }
    let normal = Kind::Char.attrs(d, NORMAL_CHAR).unwrap_or_default();
    let base = d.default_char_style();
    if normal.is_empty() {
        return base;
    }
    with_attrs(&base, &normal, "text.create").unwrap_or(base)
}

/// The attributes that type put into a document without its formatting has: those of the document's
/// `[Normal Character Style]` and `[Normal Paragraph Style]`, in the document's language.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlainType {
    style: CharStyle,
    pub(crate) para: ParaStyle,
    /// The type keeps the attributes at their size in the document, whatever the scale of its object
    /// ([`Self::at_document_size`]).
    document_size: bool,
}

impl PlainType {
    /// This type for objects that show it at its own size, also when they are scaled.
    pub(crate) fn at_document_size(self) -> Self {
        Self { document_size: true, ..self }
    }

    /// The plain type of `d`. Attributes of `[Normal Paragraph Style]` that do not read leave the
    /// defaults.
    pub(crate) fn of(d: &Document) -> Self {
        let para = style_attrs(d, true, NORMAL_PARA).and_then(|attrs| with_attrs(&ParaStyle::default(), &attrs, "edit.paste").ok());
        Self { style: TypeStyles::of(d).new_type_in(None), para: para.unwrap_or_default(), document_size: false }
    }

    pub(crate) fn font_family(&self) -> &str {
        &self.style.font_family
    }

    /// The character attributes with black for the paints, which are colors of the document. A paste
    /// converts and relinks the colors of what it adds, so [`Self::paint`] sets them afterward.
    pub(crate) fn unpainted(&self) -> CharStyle {
        let black = |p: &Paint| if p.is_none() { Paint::None } else { Paint::solid(Color::BLACK) };
        CharStyle { fill: black(&self.style.fill), stroke: black(&self.style.stroke), ..self.style.clone() }
    }

    /// Give the characters of `t`, which are in [`Self::unpainted`], the document's paints. The patterns and
    /// gradients of [`Self::at_document_size`] are stored so that they show at that size in a scaled object.
    pub(crate) fn paint(&self, t: &mut TextObject) {
        let stored = self.document_size.then(|| {
            let run = TextRun { text: "x".into(), style: self.style.clone(), inline: None };
            t.fragment_from_document(TypeFragment { runs: vec![run], paras: vec![], ruby: vec![] })
        });
        let style = stored.as_ref().and_then(|f| f.runs.first()).map_or(&self.style, |r| &r.style);
        for r in &mut t.runs {
            r.style.fill.clone_from(&style.fill);
            r.style.stroke.clone_from(&style.stroke);
        }
    }
}

/// Does `[Normal Character Style]`, or a character attribute of `[Normal Paragraph Style]`, give new
/// type one of `keys`?
pub(crate) fn normal_type_sets(d: &Document, keys: &[&str]) -> bool {
    let sets = |m: &Map<String, Value>| keys.iter().any(|k| m.contains_key(*k));
    d.char_styles.iter().any(|s| s.name == NORMAL_CHAR && sets(&s.attrs))
        || d.para_styles.iter().any(|s| s.name == NORMAL_PARA && sets(&s.char_attrs))
}

/// Does `[Normal Paragraph Style]` set character attribute `key`?
pub(crate) fn normal_para_sets(d: &Document, key: &str) -> bool {
    d.para_styles.iter().any(|s| s.name == NORMAL_PARA && s.char_attrs.contains_key(key))
}

/// `style` in the form `charStyle.new` (`para`: `paraStyle.new`) stores it in `d`, or `None` when
/// it doesn't pass its checks.
pub(crate) fn stored_style_attrs(d: &Document, para: bool, style: &StyleAttrs) -> Option<StyleAttrs> {
    let kind = if para { Kind::Para } else { Kind::Char };
    style_param(d, &style_params(kind, style), kind, "new", None).ok().flatten()
}

/// The params of `charStyle.new` or `paraStyle.new` that give `style`.
fn style_params(kind: Kind, style: &StyleAttrs) -> Value {
    match kind {
        Kind::Char => json!({ "attrs": style.attrs }),
        Kind::Para => json!({ "attrs": style.attrs, "charAttrs": style.chars }),
    }
}

/// The `attrs` and `charAttrs` of `p`, each validated ([`attrs_param`], [`checked_chars`]) against
/// the same one of `kept`. One that is left out is `kept`'s with `verb` `edit` or `setAttrs`, which
/// change a style that has both, and empty otherwise. `None` when `p` gives neither.
fn style_param(d: &Document, p: &Value, kind: Kind, verb: &str, kept: Option<&StyleAttrs>) -> Result<Option<StyleAttrs>> {
    let attrs = attrs_param(d, p, kind, verb, kept.map(|k| &k.attrs))?;
    let c = kind.cmd(verb);
    let chars = match p.get("charAttrs") {
        None | Some(Value::Null) => None,
        Some(_) if kind == Kind::Char => return Err(bad(&c, "`charAttrs` goes with a paragraph style: a character style's attributes are `attrs`")),
        Some(Value::Object(m)) => Some(checked_chars(d, m, kept.map(|k| &k.chars), &c)?),
        Some(_) => return Err(bad(&c, "charAttrs must be an object")),
    };
    if attrs.is_none() && chars.is_none() {
        return Ok(None);
    }
    let rest = kept.filter(|_| matches!(verb, "edit" | "setAttrs")).cloned().unwrap_or_default();
    Ok(Some(StyleAttrs { attrs: attrs.unwrap_or(rest.attrs), chars: chars.unwrap_or(rest.chars) }))
}

/// The character attributes `m` of a style, validated and in the form a style stores them. Those
/// that `kept` holds stay as they are ([`attrs_param`]).
fn checked_chars(d: &Document, m: &Map<String, Value>, kept: Option<&Map<String, Value>>, c: &str) -> Result<Map<String, Value>> {
    // Explicit imported selectors survive definition editing and loading. Capturing a style from
    // selected text still omits the file's selector.
    let full = char_run_attrs(&checked_char_style(d, m, kept, c)?);
    Ok(m.keys().filter_map(|k| full.get(k).map(|v| (k.clone(), v.clone()))).collect())
}

/// The name `charStyle.new` (`para`: `paraStyle.new`) gives a style when it is given none: the
/// first "Character Style N" ("Paragraph Style N") that no character style (paragraph style) of the
/// document has.
pub fn new_style_name(d: &Document, para: bool) -> String {
    let kind = if para { Kind::Para } else { Kind::Char };
    let base = if para { "Paragraph Style" } else { "Character Style" };
    (1..).map(|i| format!("{base} {i}")).find(|n| kind.attrs(d, n).is_none()).unwrap_or_else(|| base.to_string())
}

fn name_param<'a>(p: &'a Value, kind: Kind, verb: &str) -> Result<&'a str> {
    str_param(p, "name").ok_or_else(|| bad(&kind.cmd(verb), "missing `name`"))
}

/// The implicit Normal character style with the attributes `m` of a character style, checked for
/// command `c`. `kept` as in [`attrs_param`].
fn checked_char_style(d: &Document, m: &Map<String, Value>, kept: Option<&Map<String, Value>>, c: &str) -> Result<CharStyle> {
    if m.contains_key("glyphAlternate") {
        return Err(bad(c, "`glyphAlternate` belongs to one character, not to a character style (text.setGlyphAlternate sets it)"));
    }
    if m.contains_key("kerningBefore") {
        return Err(bad(c, "`kerningBefore` belongs to a line's first character, not to a character style (text.setRangeStyle sets it)"));
    }
    CharStyle::check_whole_numbers(m).map_err(|e| bad(c, e.message))?;
    let mut st = with_attrs(&d.default_char_style(), m, c)?;
    let changed = |key: &str| m.contains_key(key) && kept.and_then(|k| k.get(key)) != m.get(key);
    st.check_ranges(changed).map_err(|e| bad(c, e.message))?;
    // A language of the list, stored as its tag (as text.setFormat takes it).
    if let Some(l) = &st.language
        && kept.and_then(|k| k.get("language")) != m.get("language")
    {
        st.language = vectorcraft_doc::setup::char_language(l).map_err(|e| bad(c, e))?.map(str::to_string);
    }
    for (key, paint) in [("fill", &mut st.fill), ("stroke", &mut st.stroke)] {
        if changed(key) {
            style_paint(d, paint, key, c)?;
        }
    }
    if changed("features") {
        style_features(&st.features, kept, c)?;
    }
    Ok(st)
}

/// `base` with the character style attributes `attrs`, checked as `charStyle.new` checks its own,
/// for command `c`, `kept` as [`attrs_param`] takes it. A new font or style has none of `base`'s
/// versions or Variable Font settings.
pub(super) fn with_checked_char_attrs(
    d: &Document,
    base: &CharStyle,
    attrs: &Map<String, Value>,
    kept: &Map<String, Value>,
    c: &str,
) -> Result<CharStyle> {
    let full = char_run_attrs(&checked_char_style(d, attrs, Some(kept), c)?);
    let stored = attrs
        .keys()
        .map(|k| full.get(k).map(|v| (k.clone(), v.clone())).ok_or_else(|| bad(c, format!("unknown attribute `{k}`"))))
        .collect::<Result<Map<String, Value>>>()?;
    with_stored_char_attrs(base, &stored, c)
}

/// [`with_checked_char_attrs`] for attributes that passed the checks when they were stored.
pub(super) fn with_stored_char_attrs(base: &CharStyle, attrs: &Map<String, Value>, c: &str) -> Result<CharStyle> {
    Ok(font_change(base, with_attrs(base, attrs, c)?, attrs))
}

/// The `attrs` of `p`, validated. `kept` holds the style's current attributes (`charStyle.edit`,
/// `charStyle.setAttrs`), the target text's attributes (`charStyle.new`) or the attributes of the
/// style being copied (`charStyle.duplicate`): a language tag that is not in the list, a swatch link the document does
/// not have, or an OpenType feature tag the shaper does not know, which a file can give a style or
/// a run, stays when `attrs` keeps it.
fn attrs_param(d: &Document, p: &Value, kind: Kind, verb: &str, kept: Option<&Map<String, Value>>) -> Result<Option<Map<String, Value>>> {
    match p.get("attrs") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) => {
            // Validate against the attribute set, and store values in their canonical serialized
            // form (so comparing a style with its text's attributes is exact).
            let c = kind.cmd(verb);
            let full = match kind {
                Kind::Char => return checked_chars(d, m, kept, &c).map(Some),
                Kind::Para => {
                    let mut st = with_attrs(&ParaStyle::default(), m, &c)?;
                    // A list's number belongs to one paragraph, not to a style.
                    if st.list.is_some_and(|l| l.start.is_some()) {
                        let k = "list.start";
                        return Err(bad(&c, format!("unknown attribute `{k}`")));
                    }
                    para_ranges(&st, m, kept, &c)?;
                    sort_tabs(&mut st, m, kept);
                    // A custom Kinsoku set goes with Hard and has a name a custom set can have: one
                    // given beside None or Soft, or with a blank or built-in name, fails the call
                    // instead of being dropped.
                    if m.get("kinsoku_set").is_some_and(|v| !v.is_null()) && KINSOKU.iter().any(|k| kept.and_then(|kept| kept.get(*k)) != m.get(*k)) {
                        if st.kinsoku != vectorcraft_doc::Kinsoku::Hard {
                            return Err(bad(&c, "`kinsoku_set` goes with `kinsoku` Hard: give `kinsoku` as `hard` or leave it out"));
                        }
                        if st.kinsoku_set.is_none() {
                            return Err(bad(&c, "`kinsoku_set` needs the name of one of the document's Kinsoku sets"));
                        }
                    }
                    // A custom Kinsoku set is one of the document's, by name (any case), as
                    // `text.setFormat` chooses it; one the style already holds stays.
                    if let Some(set) = &st.kinsoku_set
                        && kept.and_then(|k| k.get("kinsoku_set")) != m.get("kinsoku_set")
                    {
                        let name = set.name.clone();
                        let found = vectorcraft_doc::KinsokuSet::named(&d.kinsoku_sets, &name).cloned().map(std::sync::Arc::new);
                        st.kinsoku_set =
                            Some(found.ok_or_else(|| bad(&c, format!("`kinsoku_set`: the document has no Kinsoku set named `{name}`")))?);
                    }
                    if let Some(set) = &st.mojikumi_set
                        && kept.and_then(|k| k.get("mojikumi_set")) != m.get("mojikumi_set")
                    {
                        let name = set.name.to_lowercase();
                        let found = d.mojikumi_sets.iter().find(|candidate| candidate.name.to_lowercase() == name);
                        let found = found.ok_or_else(|| bad(&c, format!("`mojikumi_set`: the document has no Mojikumi set named `{}`", set.name)))?;
                        st.mojikumi = found.base;
                        st.mojikumi_set = Some(std::sync::Arc::new(found.clone()));
                    }
                    para_attrs(&st)
                }
            };
            let mut out: Map<String, Value> = m.keys().filter_map(|k| full.get(k).map(|v| (k.clone(), v.clone()))).collect();
            // A style giving one key of a set keeps both, so application replaces the active set.
            for keys in PARAGRAPH_SETS {
                if keys.iter().any(|&key| m.contains_key(key)) {
                    out.extend(keys.into_iter().filter_map(|key| full.get(key).map(|value| (key.into(), value.clone()))));
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(bad(&kind.cmd(verb), "attrs must be an object")),
    }
}

/// Check the paragraph attributes of `st` (read from `attrs`) that differ from `kept` against the
/// ranges `text.setFormat` keeps them to ([`ParaStyle::check_ranges`]), the Justification options
/// as `attrs` gives them. A value `kept` has is not checked.
fn para_ranges(st: &ParaStyle, attrs: &Map<String, Value>, kept: Option<&Map<String, Value>>, c: &str) -> Result<()> {
    let changed = |key: &str| attrs.contains_key(key) && kept.and_then(|k| k.get(key)) != attrs.get(key);
    let check = |key: &str, field: Option<&str>| match field {
        None => changed(key),
        Some(field) => changed(key) && attrs.get(key).and_then(|v| v.get(field)) != kept.and_then(|k| k.get(key)).and_then(|v| v.get(field)),
    };
    // Read as given: a paragraph's attributes keep justification options in range as they load.
    let given = attrs.get("justification").filter(|_| changed("justification"));
    let justification: Option<vectorcraft_doc::JustificationOptions> =
        given.map(|g| serde_json::from_value(g.clone())).transpose().map_err(|e| bad(c, e.to_string()))?;
    st.check_ranges(justification.as_ref(), &kept_tab_stops(kept), check).map_err(|e| bad(c, e.message))
}

/// The tab stops `kept` holds, each as it reads (a stop that does not read is left out).
fn kept_tab_stops(kept: Option<&Map<String, Value>>) -> Vec<TabStop> {
    let stops = kept.and_then(|k| k.get("tabs")).and_then(Value::as_array);
    stops.into_iter().flatten().filter_map(|s| serde_json::from_value(s.clone()).ok()).collect()
}

/// `st`'s tab stops sorted by position, keeping the first of stops within 1e-6 pt of each other,
/// as `text.tabs.set` keeps them, when `attrs` changes them from `kept`.
fn sort_tabs(st: &mut ParaStyle, attrs: &Map<String, Value>, kept: Option<&Map<String, Value>>) {
    if attrs.contains_key("tabs") && kept.and_then(|k| k.get("tabs")) != attrs.get("tabs") {
        st.tabs.sort_by(|a, b| a.position.total_cmp(&b.position));
        st.tabs.dedup_by(|a, b| (a.position - b.position).abs() < 1e-6);
    }
}

/// Check a character style's `fill` or `stroke` (`key`): each solid color and gradient stop has a
/// tint from 0 to 1, and a link to a global swatch of `d`, whose color at that tint it takes. A
/// stop that prints a spot ink with process plates keeps its color, which is how they look together. A
/// gradient equal to the one its gradient swatch in `d` holds keeps the links and colors of that
/// swatch's stops, as the gradient of a text range does.
fn style_paint(d: &Document, paint: &mut vectorcraft_color::Paint, key: &str, c: &str) -> Result<()> {
    match paint {
        vectorcraft_color::Paint::Solid { color, swatch, tint } => style_color(d, color, swatch.as_deref(), *tint, key, c),
        vectorcraft_color::Paint::Gradient(g) => {
            let same = |held: &vectorcraft_color::Paint| matches!(held, vectorcraft_color::Paint::Gradient(h) if h.gradient == g.gradient);
            let swatch = g.swatch.as_deref().and_then(|name| d.swatch(name));
            let tints_fit = g.gradient.stops.iter().all(|stop| (0.0..=1.0).contains(&stop.tint));
            if tints_fit && swatch.is_some_and(|w| same(&w.paint) || same(&super::gradient::unplaced(&w.paint))) {
                return Ok(());
            }
            for stop in &mut g.gradient.stops {
                let given = stop.color;
                style_color(d, &mut stop.color, stop.swatch.as_deref(), stop.tint, key, c)?;
                if stop.swatch.as_deref().and_then(|name| d.swatch(name)).is_none_or(|w| !w.spot) {
                    // Plates beside a color that is no spot ink don't print.
                    stop.plates = None;
                } else if stop.plates.is_some() {
                    stop.color = given;
                }
            }
            d.source_stops(&mut g.gradient);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Check one color of a character style's `key` paint for [`style_paint`].
fn style_color(d: &Document, color: &mut vectorcraft_color::Color, swatch: Option<&str>, tint: f32, key: &str, c: &str) -> Result<()> {
    if !(0.0..=1.0).contains(&tint) {
        let (key, lo, hi) = (format!("{key}.tint"), 0, 1);
        return Err(bad(c, format!("`{key}` must be from {lo} to {hi}")));
    }
    if let Some(name) = swatch {
        if d.swatch(name).is_none() {
            return Err(bad(c, format!("no swatch `{name}`")));
        }
        let base = d.ink_color(name).ok_or_else(|| bad(c, format!("`{name}` is a process colour: tints apply to global and spot colours")))?;
        *color = base.tinted(tint);
    }
    Ok(())
}

/// Check a character style's OpenType `features`: at most [`vectorcraft_text::MAX_STYLE_FEATURES`]
/// tags, or no more than the `kept` attributes already list, each one the shaper knows or one the
/// `kept` attributes already list.
fn style_features(features: &[String], kept: Option<&Map<String, Value>>, c: &str) -> Result<()> {
    let kept: Vec<&str> = kept.and_then(|k| k.get("features")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let max = vectorcraft_text::MAX_STYLE_FEATURES;
    if features.len() > max.max(kept.len()) {
        return Err(bad(c, format!("features lists at most {max} tags")));
    }
    // One `-` or `+` at most, as the shaper reads a tag.
    let known = |t: &str| vectorcraft_text::OtFeatures::known_tag(t) && !t.strip_prefix(['-', '+']).unwrap_or(t).starts_with(['-', '+']);
    match features.iter().find(|t| !known(t) && !kept.contains(&t.as_str())) {
        Some(t) => Err(bad(c, format!("unknown OpenType feature `{t}`"))),
        None => Ok(()),
    }
}

/// The attributes of a new style made from nothing (no `attrs`, no text selected): while the
/// interface is in Japanese, new type's em box top-to-top leading (paragraph styles) and em box
/// centre alignment (character styles); else none (the defaults).
fn new_style_attrs(s: &Session, kind: Kind) -> Map<String, Value> {
    if !s.japanese_interface() {
        return Map::new();
    }
    let (set, default) = match kind {
        Kind::Char => {
            let st = CharStyle { char_align: vectorcraft_doc::CharAlign::EmBoxCenter, ..CharStyle::default() };
            (to_attrs(&st), to_attrs(&CharStyle::default()))
        }
        Kind::Para => {
            let st = ParaStyle { leading_model: vectorcraft_doc::LeadingModel::EmBoxTop, ..ParaStyle::default() };
            (to_attrs(&st), to_attrs(&ParaStyle::default()))
        }
    };
    set.into_iter().filter(|(k, v)| default.get(k) != Some(v)).collect()
}

// ---------- commands ----------

fn list(s: &mut Session, kind: Kind) -> Result<Value> {
    let d = &s.doc()?.doc;
    let mut names = vec![kind.normal().to_string()];
    names.extend(kind.defs(d).iter().map(|s| s.name.clone()).filter(|n| n != kind.normal()));
    let uses = uses(d, kind);
    let styles = names.iter().map(|n| {
        let style = kind.style(d, n).unwrap_or_default();
        let mut v = json!({ "name": n, "attrs": style.attrs, "uses": uses_of(&uses, kind, n) });
        if kind == Kind::Para {
            v["charAttrs"] = Value::Object(style.chars);
        }
        v
    });
    Ok(json!({ "styles": styles.collect::<Vec<_>>() }))
}

fn new(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    new_from(s, p, kind, None)
}

/// `charStyle.new`, `paraStyle.new`: `copied` holds the attributes of the style a copy is made of
/// (`charStyle.duplicate`), which `attrs` keeps as [`attrs_param`] keeps the target text's.
fn new_from(s: &mut Session, p: &Value, kind: Kind, copied: Option<&StyleAttrs>) -> Result<Value> {
    let c = kind.cmd("new");
    let target = selection_attrs(s, p, kind, "new")?;
    let style = match style_param(&s.doc()?.doc, p, kind, "new", copied.or(target.as_ref()))? {
        Some(a) => a,
        None => match target {
            Some(a) => {
                if let Some(align) = new_type_align(s, p, kind, "new")? {
                    s.note_journal("charAlign", json!(align));
                }
                a
            }
            None => {
                let a = new_style_attrs(s, kind);
                s.note_journal("attrs", Value::Object(a.clone()));
                StyleAttrs { attrs: a, chars: Map::new() }
            }
        },
    };
    let d = &s.doc()?.doc;
    let name = match super::recorded_text(p, "name", &c)? {
        Some(n) => n.trim().to_string(),
        None => new_style_name(d, kind == Kind::Para),
    };
    if name.is_empty() {
        return Err(bad(&c, "give the style a name"));
    }
    if kind.attrs(d, &name).is_some() {
        return Err(bad(&c, format!("a style named `{name}` already exists")));
    }
    let n2 = name.clone();
    s.edit(if kind == Kind::Char { "New Character Style" } else { "New Paragraph Style" }, |d, _| {
        kind.defs_mut(d).push(style.def(n2));
        Ok(())
    })?;
    Ok(json!({ "name": name }))
}

fn apply(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let c = kind.cmd("apply");
    let name = name_param(p, kind, "apply")?.to_string();
    let d = &s.doc()?.doc;
    let attrs = kind.attrs(d, &name).ok_or_else(|| bad(&c, format!("no style `{name}`")))?;
    let normal = kind.attrs(d, kind.normal()).unwrap_or_default();
    let clear = recorded_switch_or(p, "clearOverrides", false, &c)?;
    // The style sets a leading, or clearing overrides gives the text Normal's.
    let sets_leading = kind == Kind::Char && (attrs.contains_key("leading") || (clear && normal.contains_key("leading")));
    let style_name = (name != kind.normal()).then(|| name.clone());
    // A Type tool range or whole text objects.
    let text_range = super::typecmd::TextRange::parse(p, &c)?;
    let given = object_param(p, "id", &c)?;
    let range = given.filter(|_| text_range.is_some());
    let ids = match given {
        Some(id) => text_targets(s, &json!({ "ids": [id.0] }), &c)?,
        None => text_targets(s, p, &c)?,
    };
    // A range is a part of one type object, so a group with type in it takes none.
    if range.is_some_and(|id| ids != [id]) {
        return Err(bad(&c, "no text objects selected"));
    }
    // Characters: Normal and the character attributes of the paragraph's style, then the style, over
    // the defaults (clear) or over the current attributes.
    let char_default = d.default_char_style();
    let styles = TypeStyles::of(d);
    struct Layer {
        para: Option<String>,
        base: CharStyle,
        attrs: Map<String, Value>,
        /// For Normal under a paragraph style that sets a font or its settings: text in that font has
        /// the base's settings.
        own_font: bool,
        /// Does clearing overrides give the leading that the paragraph's style sets?
        leading: bool,
    }
    let layer = |para: Option<&str>| -> Result<Layer> {
        let name = para.map(str::to_string);
        if !styles.holds_chars() {
            let base = match with_attrs(&char_default, &normal, &c) {
                Err(e) if clear => return Err(e),
                base => base.unwrap_or_else(|_| char_default.clone()),
            };
            return Ok(Layer { para: name, base, attrs: attrs.clone(), own_font: false, leading: false });
        }
        let (over, mut attrs) = (styles.para_attrs(para), attrs.clone());
        let leading = clear && over.contains_key("leading");
        let own_font = style_name.is_none() && FONT.into_iter().chain(font_selectors().map(|(k, _)| k)).any(|k| over.contains_key(k));
        if style_name.is_none() {
            // The paragraph's style lies over Normal.
            for (k, over) in over {
                if let Some(v) = attrs.get_mut(&k) {
                    *v = over;
                }
            }
        }
        Ok(Layer { para: name, base: styles.base(para), attrs, own_font, leading })
    };
    let char_fn = |cur: &CharStyle, layer: &Layer| -> Result<CharStyle> {
        let base = if clear { &layer.base } else { cur };
        let mut st = font_change(base, with_attrs(base, &layer.attrs, &c)?, &layer.attrs);
        let font = |st: &CharStyle| (st.font_family.clone(), st.font_style.clone());
        // Normal's settings are those of its own font.
        let normal_font =
            [("font_family", &st.font_family), ("font_style", &st.font_style)].iter().all(|(k, v)| attrs.get(*k).is_none_or(|n| *n == json!(v)));
        if layer.own_font && (font(&st) == font(&layer.base) || !normal_font) {
            // Text that goes to the paragraph style's font takes that font's settings; text already
            // in it, those that Normal sets too. Text in a third font keeps its own.
            let moved = font(&st) != font(cur);
            let none = CharStyle::default();
            let from = if font(&st) == font(&layer.base) {
                &layer.base
            } else if moved {
                &none
            } else {
                cur
            };
            if moved || attrs.contains_key("fontAxes") {
                st.font_axes.clone_from(&from.font_axes);
            }
            if moved || attrs.contains_key("font_version") {
                st.font_version.clone_from(&from.font_version);
            }
            if moved || attrs.contains_key(FONT_POSTSCRIPT) {
                st.font_postscript.clone_from(&from.font_postscript);
            }
        }
        // A named style that brings text back to the font under it brings that font's settings too,
        // but those it sets itself.
        if style_name.is_some() && font(&st) != font(cur) && font(&st) == font(&layer.base) {
            if !layer.attrs.contains_key("fontAxes") {
                st.font_axes.clone_from(&layer.base.font_axes);
            }
            if !layer.attrs.contains_key("font_version") {
                st.font_version.clone_from(&layer.base.font_version);
            }
            if !layer.attrs.contains_key(FONT_POSTSCRIPT) {
                st.font_postscript.clone_from(&layer.base.font_postscript);
            }
        }
        st.style_name = style_name.clone();
        restore_unstyled(&mut st, cur, &styles, layer.para.as_deref(), |k| clear || layer.attrs.contains_key(k));
        Ok(st)
    };
    let para_fn = |cur: &ParaStyle| -> Result<ParaStyle> {
        let base = if clear { with_attrs(&ParaStyle::default(), &normal, &c)? } else { cur.clone() };
        let mut st = with_attrs(&base, &attrs, &c)?;
        st.style_name = style_name.clone();
        Ok(st)
    };
    let count = ids.len();
    // Like `text.setFormat`, only a style given to whole text objects changes what a graph keeps.
    let whole = range.map_or(&ids[..], |_| &ids[..0]);
    s.edit_named("Apply {name}", &name, name == kind.normal(), |d, _| {
        let legends = LegendFills::before(d, whole);
        // The graph labels among the text, by the paragraph style their graph keeps for their kind.
        let labels = super::graph::kept_label_para_styles(d, ids.iter().copied());
        // By the paragraph's style.
        let mut layers: HashMap<Option<String>, Layer> = HashMap::new();
        let mut changes = TypeChanges::new(styles.clone(), styles.clone());
        // The frames whose first and whose last paragraph get the style.
        let mut ends: HashMap<NodeId, (bool, bool)> = HashMap::new();
        for id in &ids {
            let Some(t) = text_mut(d, *id) else { continue };
            let label_runs = labels.contains_key(id).then(|| t.runs.clone());
            // The first character given the style's leading.
            let mut leading_at = None;
            match kind {
                Kind::Char => {
                    let len = vectorcraft_text::edit::runs_len(&t.runs);
                    let (a, b) = match (range, text_range) {
                        (Some(_), Some(r)) => r.bytes(t),
                        _ => (0, len),
                    };
                    let names = if styles.holds_chars() { para_names(t) } else { vec![] };
                    let mut err = None;
                    restyle_paragraphs(
                        &mut t.runs,
                        a.min(b),
                        a.max(b),
                        |i| names.get(i).and_then(Option::as_ref),
                        |at, para, cur| {
                            use std::collections::hash_map::Entry;
                            let layer = match layers.entry(para.cloned()) {
                                Entry::Occupied(e) => e.into_mut(),
                                Entry::Vacant(e) => match layer(para.map(String::as_str)) {
                                    Ok(l) => e.insert(l),
                                    Err(e) => {
                                        err = Some(e);
                                        return None;
                                    }
                                },
                            };
                            if layer.leading {
                                leading_at.get_or_insert(at);
                            }
                            char_fn(cur, layer).map_err(|e| err = Some(e)).ok()
                        },
                    );
                    if let Some(e) = err {
                        return Err(e);
                    }
                    if sets_leading {
                        leading_at = super::typecmd::styled_start(t, a.min(b), a.max(b));
                    }
                }
                Kind::Para => {
                    let mut v = t.paragraph_styles();
                    let span = match (range, text_range) {
                        (Some(_), Some(r)) => r.paras(t),
                        _ => 0..v.len(),
                    };
                    ends.insert(*id, (span.start == 0, span.end >= v.len()));
                    let names = para_names(t);
                    let mut moves: Vec<Option<StyleMove>> = vec![None; v.len()];
                    for (st, to) in v.iter_mut().zip(&mut moves).take(span.end).skip(span.start) {
                        *to = Some((st.style_name.clone(), style_name.clone()));
                        *st = para_fn(st)?;
                    }
                    t.set_paragraph_styles(v);
                    // The characters follow, keeping their own styles and, without
                    // `clearOverrides`, their overrides.
                    let mut follow = |t: &mut TextObject| restyle_chars(t, &mut changes, clear, &moves).1;
                    leading_at = if labels.contains_key(id) { with_label_gradients_placed(&styles, &names, t, follow) } else { follow(t) };
                }
            }
            if let Some(before) = label_runs {
                fit_new_gradients(t, &before);
            }
            // With Block on, a leading the style sets goes to the frame's line gap.
            match leading_at {
                Some(at) => super::typecmd::refresh_with_given_leading(t, at),
                None => refresh_bounds(t),
            }
        }
        // The rest of a paragraph that a threaded frame shares with the frames beside it is cleared
        // too. The re-flow then puts it in the style.
        if clear && changes.holds_chars() {
            for (id, first) in super::threads::paragraphs_shared(d, &ends) {
                let Some(t) = text_mut(d, id) else { continue };
                let mut moves: Vec<Option<StyleMove>> = para_names(t).into_iter().map(|from| Some((from, style_name.clone()))).collect();
                let shared = if first { 0 } else { moves.len() - 1 };
                moves.iter_mut().enumerate().filter(|(i, _)| *i != shared).for_each(|(_, m)| *m = None);
                // The re-flow measures a frame again only when it gives it other text or styles.
                match restyle_chars(t, &mut changes, true, &moves) {
                    (_, Some(at)) => super::typecmd::refresh_with_given_leading(t, at),
                    (true, None) => refresh_bounds(t),
                    (false, None) => {}
                }
            }
        }
        if range.is_some() {
            return Ok(());
        }
        let kept = match kind {
            Kind::Char => keep_label_characters(d, &labels, &|para, cur| char_fn(cur, &layer(para)?).map(Some)),
            Kind::Para => {
                let changes = std::cell::RefCell::new(changes);
                let to = style_name.as_deref();
                keep_label_characters(d, &labels, &|from, cur| {
                    let (mut changes, cur) = (changes.borrow_mut(), with_style_placement(&styles, from, cur));
                    Ok(if clear { changes.clear(from, to, &cur) } else { changes.follow(from, to, &cur) })
                })?;
                let labels: Vec<NodeId> = labels.into_keys().collect();
                super::graph::capture_label_paragraphs(d, &labels, &|para| {
                    *para = para_fn(para)?;
                    Ok(())
                })?;
                Ok(())
            }
        };
        legends.settle(d, &styles, clear.then_some(kind));
        kept
    })?;
    Ok(json!({ "count": count }))
}

/// What a graph keeps of the look of its legend labels: their paragraph style, character style and fill, and whether the
/// fill is their own ([`LabelStyles::legend_fill_is_own`]).
struct LegendFill {
    para: Option<String>,
    name: Option<String>,
    fill: Option<vectorcraft_color::Paint>,
    own: bool,
}

impl LegendFill {
    fn of(l: &LabelStyles) -> Self {
        Self {
            para: l.legend_para.as_ref().and_then(|para| para.style_name.clone()),
            name: l.legend.as_ref().and_then(|st| st.style_name.clone()),
            fill: l.legend.as_ref().map(|st| st.fill.clone()),
            own: l.legend_fill_is_own(),
        }
    }

    /// The fill that the styles over `[Normal Character Style]` give labels in paragraph style `para` and character style
    /// `name`, as a graph keeps it.
    fn given(styles: &TypeStyles, para: Option<&str>, name: Option<&str>) -> Option<vectorcraft_color::Paint> {
        let sets = styles.attrs_over_normal(para, name).contains_key("fill");
        sets.then(|| super::gradient::unplaced_in_shape(&styles.layered(para, name).fill))
    }

    /// After an edit of the styles of legend labels that kept `self` and now keep `l`, from the styles `was` to `now`,
    /// say in `l` whether their fill is their own. A fill that a style over `[Normal Character Style]` gives is, black
    /// included. The default black that is left where the style that gave the fill no longer does, or where the edit
    /// cleared the fill as an override (`cleared`, by the kind of style applied), is not: a pie then picks black or white
    /// by the wedge. A fill the edit left alone stays what it was.
    fn settle(&self, l: &mut LabelStyles, was: &TypeStyles, now: &TypeStyles, cleared: Option<Kind>) {
        let after = Self::of(l);
        let name = after.name.as_deref();
        let (old, new) = (Self::given(was, self.para.as_deref(), name), Self::given(now, after.para.as_deref(), name));
        let left = match cleared {
            Some(Kind::Char) => true,
            // Applying a paragraph style clears the overrides of the attributes that the styles set.
            Some(Kind::Para) => old.is_some(),
            None => false,
        };
        let same =
            |given: &Option<vectorcraft_color::Paint>| given.as_ref().zip(after.fill.as_ref()).is_some_and(|(given, fill)| fits_alike(given, fill));
        let own = if new.is_some() { self.own || same(&new) } else { self.own && !left && self.fill == after.fill && !same(&old) };
        if own {
            l.legend_fill_set |= !l.legend_fill_is_own();
        } else if l.legend_fill_set {
            l.legend_fill_set = false;
            // A fill that is not the default black stays marked as the labels' own.
            l.mark_own_legend_fill();
        }
    }
}

/// The [`LegendFill`] of each graph that generates some legend labels, with one of those labels, read before their styles
/// change.
pub(crate) struct LegendFills(Vec<(NodeId, NodeId, LegendFill)>);

impl LegendFills {
    /// Read the graphs of `d` that generate the legend labels among `ids`. The labels that a pie draws white on its dark
    /// wedges take the black it keeps, so that they follow a style as the kept fill does.
    pub(crate) fn before(d: &mut Document, ids: &[NodeId]) -> Self {
        let fills = super::graph::legend_label_graphs(d, ids)
            .into_iter()
            .filter_map(|(id, label)| Some((id, label, LegendFill::of(&d.node(id)?.extras().graph.as_deref()?.label_styles))))
            .collect();
        super::graph::drop_wedge_contrast(d, ids);
        Self(fills)
    }

    /// Settle whether the legend fill of each graph is its labels' own ([`LegendFill::settle`]), after an edit put the
    /// labels in other styles of `styles`, and draw the labels of the pies that pick their fill in black or white by
    /// their wedges.
    pub(crate) fn settle(self, d: &mut Document, styles: &TypeStyles, cleared: Option<Kind>) {
        for (id, label, before) in &self.0 {
            // A graph keeps no character style for labels in a paragraph style that gives them the default black. It needs
            // one to keep that fill as theirs.
            let unkept = d.node(*id).and_then(|n| n.extras().graph.as_deref()).is_some_and(|g| {
                let now = LegendFill::of(&g.label_styles);
                now.fill.is_none() && LegendFill::given(styles, now.para.as_deref(), None).is_some()
            });
            if unkept {
                super::graph::capture_label_styles_given(d, &[*label], &|_| {});
            }
            if let Some(g) = d.node_mut(*id).and_then(|n| n.extras_if_any()).and_then(|e| e.graph.as_deref_mut()) {
                before.settle(&mut g.label_styles, styles, styles, cleared);
            }
        }
        let graphs: Vec<NodeId> = self.0.into_iter().map(|(id, ..)| id).collect();
        super::graph::set_wedge_contrast(d, &graphs);
    }
}

/// What a graph's kept character style becomes in the paragraph style of that name (`None`: no change).
type CharStyleChange<'a> = dyn Fn(Option<&str>, &CharStyle) -> Result<Option<CharStyle>> + 'a;

/// Give the character style each graph keeps for the kinds of the labels `labels` (by label, the paragraph style kept
/// for its kind) what `change` makes of it in that paragraph style (`None`: no change), so that the labels keep an
/// applied style when the graph is drawn again.
fn keep_label_characters(d: &mut Document, labels: &HashMap<NodeId, Option<String>>, change: &CharStyleChange<'_>) -> Result<()> {
    let ids: Vec<NodeId> = labels.keys().copied().collect();
    let failed = std::cell::RefCell::new(None);
    let kept = |id: NodeId, st: &mut CharStyle| match change(labels.get(&id).and_then(Option::as_deref), st) {
        Ok(Some(mut next)) => {
            without_new_placement(&mut next, st);
            *st = next;
        }
        Ok(None) => {}
        Err(e) => *failed.borrow_mut() = Some(e),
    };
    super::graph::capture_label_text(d, &ids, Some(&kept), None)?;
    failed.into_inner().map_or(Ok(()), Err)
}

/// `kept`, the character style a graph keeps for labels in paragraph style `para`, with each gradient that `styles` give
/// such characters placed as the style places it. The graph keeps gradients without their placement
/// ([`without_new_placement`]), and a gradient that differs from the style's counts as set on the characters.
pub(crate) fn with_style_placement(styles: &TypeStyles, para: Option<&str>, kept: &CharStyle) -> CharStyle {
    let mut st = kept.clone();
    if [&st.fill, &st.stroke].into_iter().any(|paint| matches!(paint, vectorcraft_color::Paint::Gradient(_))) {
        let look = styles.layered(para, st.style_name.as_deref());
        for (own, given) in [(&mut st.fill, &look.fill), (&mut st.stroke, &look.stroke)] {
            // A graph of an older file kept the gradient without its aspect ratio and focal point.
            if fits_alike(given, own) || super::gradient::unplaced(given) == *own {
                own.clone_from(given);
            }
        }
    }
    st
}

/// Run `change`, which gives the characters of `t` another style, on graph label `t` with its gradients placed as
/// `styles` place them in the paragraph styles `paras`, by paragraph ([`with_style_placement`]): a graph draws its labels
/// with gradients that have no placement. The gradients that `change` sets lose their placement ([`fit_new_gradients`]).
fn with_label_gradients_placed<R>(styles: &TypeStyles, paras: &[Option<String>], t: &mut TextObject, change: impl FnOnce(&mut TextObject) -> R) -> R {
    let before = t.runs.clone();
    restyle_paragraphs(
        &mut t.runs,
        0,
        usize::MAX,
        |i| paras.get(i).and_then(Option::as_deref),
        |_, para, cur| Some(with_style_placement(styles, *para, cur)),
    );
    let out = change(t);
    fit_new_gradients(t, &before);
    out
}

/// Take the placement off the fill and stroke gradients on the characters of graph label `t` that differ from those the
/// same characters have in `before`, its runs before an edit of their styles, so that they fit the label as they do when
/// the graph is drawn again.
fn fit_new_gradients(t: &mut TextObject, before: &[vectorcraft_doc::TextRun]) {
    let mut at = 0;
    for run in before {
        let end = at + run.text.len();
        vectorcraft_text::edit::restyle_range(&mut t.runs, at, end, |st| without_new_placement(st, &run.style));
        at = end;
    }
}

/// Take the placement off the gradients of `st` that differ from those of `kept`, the style a graph keeps for its
/// labels, so that they fit each label with the aspect ratio and focal point they have.
pub(crate) fn without_new_placement(st: &mut CharStyle, kept: &CharStyle) {
    for (own, was) in [(&mut st.fill, &kept.fill), (&mut st.stroke, &kept.stroke)] {
        if own != was {
            *own = if fits_alike(own, was) { was.clone() } else { super::gradient::fitted_to_labels(own) };
        }
    }
}

/// Whether paints `a` and `b` look the same on each label they fit: the same paint, or gradients that differ only in
/// where they are placed, with the same aspect ratio and focal point.
fn fits_alike(a: &vectorcraft_color::Paint, b: &vectorcraft_color::Paint) -> bool {
    use super::gradient::unplaced_in_shape;
    use vectorcraft_color::Paint;

    let (Paint::Gradient(mut a), Paint::Gradient(mut b)) = (unplaced_in_shape(a), unplaced_in_shape(b)) else { return a == b };
    // The aspect ratio, and the focal point in the circle that the gradient's ellipse is made from. Without a shape it is
    // round, with the focal point in the center.
    let shape = |shape: Option<vectorcraft_color::GradientGeom>| {
        shape.map_or([1.0, 0.0, 0.0], |shape| {
            let focal = shape.focal.zip(shape.unit_frame()).map_or(craft_geom::Point::ZERO, |(at, frame)| frame.inverse() * at);
            [shape.aspect, focal.x, focal.y]
        })
    };
    let (shape_a, shape_b) = (shape(a.shape.take()), shape(b.shape.take()));
    a == b && shape_a.iter().zip(shape_b).all(|(a, b)| (a - b).abs() < 1e-9)
}

fn redefine_to(s: &mut Session, kind: Kind, name: &str, new_attrs: StyleAttrs, verb: &str) -> Result<Value> {
    let d = &s.doc()?.doc;
    let old = kind.style(d, name).ok_or_else(|| bad(&kind.cmd(verb), format!("no style `{name}`")))?;
    if old.same(kind == Kind::Para, &new_attrs) {
        return ok();
    }
    let name = name.to_string();
    s.edit_named("Redefine {name}", &name, name == kind.normal(), |d, _| set_definition(d, kind, &name, &old, &new_attrs))?;
    ok()
}

/// Give style `name` of `d` the attributes `new_attrs` (it had `old`), and the text in it that
/// follows the old definition the new one (users keep their overrides).
fn set_definition(d: &mut Document, kind: Kind, name: &str, old: &StyleAttrs, new_attrs: &StyleAttrs) -> Result<()> {
    define(d, kind, name, name, new_attrs);
    update_users(d, kind, name, old, new_attrs)
}

/// Give style `name` of `d` the name `to` and the attributes `style`. A Normal style that was
/// never redefined has no definition yet, and gets one.
fn define(d: &mut Document, kind: Kind, name: &str, to: &str, style: &StyleAttrs) {
    let new = style.clone().def(to);
    match kind.defs_mut(d).iter_mut().find(|def| def.name == name) {
        Some(def) => *def = new,
        None => kind.defs_mut(d).push(new),
    }
}

/// Redefine `[Normal Character Style]` of `d` with `attrs` (attributes as `charStyle.new` stores
/// them), as Redefine Character Style does: the type in it takes the new attributes and keeps its
/// overrides, and type in the other character styles takes those that its styles leave out. Nothing
/// changes when `attrs` is the current definition.
pub(crate) fn redefine_normal_char(d: &mut Document, attrs: &Map<String, Value>) -> Result<()> {
    let old = Kind::Char.style(d, NORMAL_CHAR).unwrap_or_default();
    if same_style(false, &old.attrs, attrs) {
        return Ok(());
    }
    set_definition(d, Kind::Char, NORMAL_CHAR, &old, &StyleAttrs { attrs: attrs.clone(), chars: Map::new() })
}

/// Those of the character attributes `chars` that differ from `normal`, what `[Normal Character
/// Style]` gives: `[Normal Paragraph Style]`, which lies over it for all type, leaves it the others.
/// A font of its own keeps its family, style and settings together.
fn differing_chars(mut chars: Map<String, Value>, normal: &Map<String, Value>) -> Map<String, Value> {
    let font: Vec<&str> = FONT.into_iter().chain(font_selectors().map(|(k, _)| k)).collect();
    let own_font = font.iter().any(|k| chars.get(*k) != normal.get(*k));
    chars.retain(|k, v| (own_font && font.contains(&k.as_str())) || !same_attr(k, Some(v), normal.get(k)));
    chars
}

fn redefine(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let name = name_param(p, kind, "redefine")?.to_string();
    // A style that gives a font's PostScript name takes the text's, so its users keep theirs.
    let named = kind.style(&s.doc()?.doc, &name).is_some_and(|a| [&a.attrs, &a.chars].iter().any(|m| m.contains_key(FONT_POSTSCRIPT)));
    let char_map = if named { char_run_attrs } else { char_attrs };
    let normal_para = kind == Kind::Para && name == NORMAL_PARA;
    // Where no style sets them, new type takes its language from the document or the preferences,
    // and its Character Alignment from the interface language.
    let align = new_type_align(s, p, kind, "redefine")?;
    let mut attrs = selection_attrs_as(s, p, kind, "redefine", char_map, align)?
        .ok_or_else(|| bad(&kind.cmd("redefine"), "select text to redefine the style from"))?;
    // A replay takes the same alignment whatever its interface.
    if let Some(a) = align {
        s.note_journal("charAlign", json!(a));
    }
    if normal_para {
        let mut normal = TypeStyles::of(&s.doc()?.doc).new_type();
        if normal.language.is_none() {
            normal.language = super::create::new_type_language(s);
        }
        if let Some(a) = align {
            normal.char_align = a;
        }
        attrs.chars = differing_chars(attrs.chars, &char_map(&normal));
    }
    redefine_to(s, kind, &name, attrs, "redefine")
}

fn set_attrs(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let name = name_param(p, kind, "setAttrs")?.to_string();
    let d = &s.doc()?.doc;
    let old = kind.style(d, &name);
    let attrs = style_param(d, p, kind, "setAttrs", old.as_ref())?.ok_or_else(|| bad(&kind.cmd("setAttrs"), "missing `attrs`"))?;
    redefine_to(s, kind, &name, attrs, "setAttrs")
}

fn edit_style(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let c = kind.cmd("edit");
    let name = name_param(p, kind, "edit")?.to_string();
    let to = str_param(p, "to").ok_or_else(|| bad(&c, "missing `to`"))?.trim().to_string();
    let d = &s.doc()?.doc;
    let old = kind.style(d, &name).ok_or_else(|| bad(&c, format!("no style `{name}`")))?;
    let attrs = style_param(d, p, kind, "edit", Some(&old))?.ok_or_else(|| bad(&c, "missing `attrs`"))?;
    // The Normal style takes new attributes but keeps its name.
    if name == kind.normal() && to != name {
        return Err(bad(&c, format!("`{name}` can't be renamed")));
    }
    if to.is_empty() {
        return Err(bad(&c, "give the style a name"));
    }
    if to != name && kind.attrs(d, &to).is_some() {
        return Err(bad(&c, format!("a style named `{to}` already exists")));
    }
    if to == name && old.same(kind == Kind::Para, &attrs) {
        return ok();
    }
    s.edit(if kind == Kind::Char { "Character Style Options" } else { "Paragraph Style Options" }, |d, _| {
        define(d, kind, &name, &to, &attrs);
        update_users(d, kind, &name, &old, &attrs)?;
        if to != name {
            each_style_name_mut(d, kind, &mut |style_name| {
                if style_name.as_deref() == Some(name.as_str()) {
                    *style_name = Some(to.clone());
                }
            })?;
        }
        Ok(())
    })?;
    ok()
}

fn duplicate(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let name = name_param(p, kind, "duplicate")?.to_string();
    let d = &s.doc()?.doc;
    let style = kind.style(d, &name).ok_or_else(|| bad(&kind.cmd("duplicate"), format!("no style `{name}`")))?;
    // `new` trims the name, so the copy is named from the trimmed one.
    let stem = name.trim();
    let copy = (1..)
        .map(|i| if i == 1 { format!("{stem} copy") } else { format!("{stem} copy {i}") })
        .find(|n| kind.attrs(d, n).is_none())
        .unwrap_or_else(|| format!("{stem} copy"));
    let mut params = style_params(kind, &style);
    params["name"] = json!(copy);
    new_from(s, &params, kind, Some(&style))
}

fn rename(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let c = kind.cmd("rename");
    let name = name_param(p, kind, "rename")?.to_string();
    let to = str_param(p, "to").ok_or_else(|| bad(&c, "missing `to`"))?.trim().to_string();
    let d = &s.doc()?.doc;
    if name == kind.normal() || !kind.defs(d).iter().any(|s| s.name == name) {
        return Err(bad(&c, format!("`{name}` can't be renamed")));
    }
    if to.is_empty() || kind.attrs(d, &to).is_some() {
        return Err(bad(&c, format!("`{to}` is empty or already used")));
    }
    s.edit("Rename Style", |d, _| {
        if let Some(def) = kind.defs_mut(d).iter_mut().find(|s| s.name == name) {
            def.name = to.clone();
        }
        each_style_name_mut(d, kind, &mut |n| {
            if n.as_deref() == Some(name.as_str()) {
                *n = Some(to.clone());
            }
        })
    })?;
    ok()
}

fn delete(s: &mut Session, p: &Value, kind: Kind) -> Result<Value> {
    let c = kind.cmd("delete");
    let names: Vec<String> = match p.get("names") {
        Some(v) => v
            .as_array()
            .and_then(|a| a.iter().map(|n| n.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
            .ok_or_else(|| bad(&c, "`names` must be an array of style names"))?,
        None => vec![name_param(p, kind, "delete")?.to_string()],
    };
    if names.is_empty() {
        return Err(bad(&c, "missing `name`"));
    }
    let defs = kind.defs(&s.doc()?.doc);
    if let Some(name) = names.iter().find(|n| *n == kind.normal() || !defs.iter().any(|s| s.name == **n)) {
        return Err(bad(&c, format!("`{name}` can't be deleted")));
    }
    s.edit(if names.len() > 1 { "Delete Styles" } else { "Delete Style" }, |d, _| {
        kind.defs_mut(d).retain(|s| !names.contains(&s.name));
        each_style_name_mut(d, kind, &mut |n| {
            if n.as_ref().is_some_and(|n| names.contains(n)) {
                *n = None;
            }
        })
    })?;
    ok()
}

/// The styles no text uses (see [`uses`]), in the order the panel lists them, without the Normal
/// style.
fn unused(s: &mut Session, kind: Kind) -> Result<Value> {
    let d = &s.doc()?.doc;
    let uses = uses(d, kind);
    let names: Vec<&str> = kind.defs(d).iter().map(|s| s.name.as_str()).filter(|n| *n != kind.normal() && uses_of(&uses, kind, n) == 0).collect();
    Ok(json!({ "names": names }))
}

/// The styles of `kind` in `src` that load, with their source names so that art in the file keeps
/// referring to them: not the Normal style, and not one whose attributes don't read, whose sizes,
/// scales, leading, tracking, kerning, shifts, rotation, Insert Aki, Tsume, diacritic positions, Warichu Settings, Small Caps,
/// variable font axes, paint opacity or stroke weight, miter limit or dashes are out of the range `charStyle.new` takes ([`CharStyle::check_ranges`]), whose
/// indents, spacing, Hyphenation or Justification options or tab stops are out of the range
/// `paraStyle.new` takes, or whose name is empty, which are skipped. The character attributes of a
/// paragraph style are checked as those of a character style. → (the styles, the names in
/// `src` of those skipped)
fn loadable(src: &Document, kind: Kind) -> (Vec<TextStyleDef>, Vec<String>) {
    const RANGED: &[&str] = &[
        "size",
        "h_scale",
        "v_scale",
        "leading",
        "tracking",
        "kerning",
        "kerningBefore",
        "baseline_shift",
        "rotation",
        "akiLeft",
        "akiRight",
        "tsume",
        "diacriticHorizontal",
        "diacriticVertical",
        "tcyUpDown",
        "tcyLeftRight",
        "warichuLines",
        "warichuCharsBefore",
        "warichuCharsAfter",
        "warichuGap",
        "warichuScale",
        "fill_opacity",
        "stroke_opacity",
        "stroke_width",
        "stroke_miter_limit",
        "stroke_dash",
        "small_caps",
        "fontAxes",
        "left_indent",
        "right_indent",
        "first_line_indent",
        "space_before",
        "space_after",
        "hyphenation",
        "justification",
        "tabs",
    ];
    let (mut defs, mut skipped) = (vec![], vec![]);
    for def in kind.defs(src) {
        let name = def.name.as_str();
        if name.trim() == kind.normal() {
            continue;
        }
        // Paints, features and language are taken as the file stores them; the ranged values are checked.
        let style = StyleAttrs { attrs: def.attrs.clone(), chars: if kind == Kind::Para { def.char_attrs.clone() } else { Map::new() } };
        let mut kept = style.clone();
        for m in [&mut kept.attrs, &mut kept.chars] {
            m.retain(|k, _| !RANGED.contains(&k.as_str()));
        }
        match style_param(src, &style_params(kind, &style), kind, "load", Some(&kept)).ok().flatten().filter(|_| !name.trim().is_empty()) {
            Some(style) => defs.push(style.def(name)),
            None => skipped.push(def.name.clone()),
        }
    }
    (defs, skipped)
}

/// Load Character Styles, Load Paragraph Styles and Load All Styles: the `kinds` of style of the
/// document `p` gives (`path`, `data` or `dataBase64`) added to the active one with the swatches and
/// patterns they paint with, as Paste adds those of pasted type ([`import_text_styles`]).
fn load(s: &mut Session, p: &Value, kinds: &[Kind]) -> Result<Value> {
    let label = match kinds {
        [Kind::Char] => "Load Character Styles",
        [Kind::Para] => "Load Paragraph Styles",
        _ => "Load All Styles",
    };
    let c = &match kinds {
        [kind] => kind.cmd("load"),
        _ => "textStyle.loadAll".to_string(),
    };
    let path = str_param(p, "path");
    let too_large = || bad(c, format!("the file is larger than {} MB", MAX_LOAD_BYTES >> 20));
    let bytes: std::borrow::Cow<[u8]> = match (path, str_param(p, "data"), str_param(p, "dataBase64")) {
        (Some(path), ..) => super::fileio::read_file_head(path, MAX_LOAD_BYTES + 1)?.into(),
        (None, Some(text), _) => text.as_bytes().into(),
        (None, None, Some(b64)) if b64.len() > MAX_LOAD_BYTES / 3 * 4 + 4 => return Err(too_large()),
        (None, None, Some(b64)) => vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(c, "bad dataBase64"))?.into(),
        _ => return Err(bad(c, "give `path`, `data` or `dataBase64`")),
    };
    if bytes.len() > MAX_LOAD_BYTES {
        return Err(too_large());
    }
    let file = str_param(p, "name").or(path).unwrap_or("Styles");
    let src = super::fileio::load(file, &bytes).map_err(|e| bad(c, e.to_string()))?;
    if src.preview_only {
        return Err(bad(c, "only this Affinity file's embedded preview could be read; use File › Open to see it with its warning"));
    }
    // The source with only the styles that load. Those of a kind not loaded still come along when
    // a pattern or symbol that a loaded style paints with sets type in them.
    let mut src = src.doc;
    let mut skipped = [vec![], vec![]];
    for kind in [Kind::Char, Kind::Para] {
        let (defs, names) = loadable(&src, kind);
        *kind.defs_mut(&mut src) = defs;
        if kinds.contains(&kind) {
            skipped[usize::from(kind == Kind::Para)] = names;
        }
    }
    let (chars, paras) = (kinds.contains(&Kind::Char), kinds.contains(&Kind::Para));
    let mut trial = (*s.doc()?.doc).clone();
    let (mut placed, mut warnings) = import_text_styles(&src, &mut trial, chars, paras)?;
    // An undo step only when the document changes. The step takes the document the import made,
    // unless the edit first ends a typing session, which can change the document it starts from.
    if trial != *s.doc()?.doc {
        if super::typing_in_progress(s) {
            (placed, warnings) = s.edit(label, |d, _| import_text_styles(&src, d, chars, paras))?;
        } else {
            s.edit(label, |d, _| {
                *d = trial;
                Ok(())
            })?;
        }
    }
    let reply = |para: bool| {
        let names = |added: bool| placed.iter().filter(|p| p.para == para && p.added == added).map(|p| p.name.as_str()).collect::<Vec<_>>();
        json!({ "added": names(true), "existing": names(false), "skipped": skipped[usize::from(para)] })
    };
    let mut out = match kinds {
        [kind] => reply(*kind == Kind::Para),
        _ => json!({ "charStyles": reply(false), "paraStyles": reply(true) }),
    };
    Imported::warn(&warnings, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests;
