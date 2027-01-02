//! The paragraph styles of the text document (`/0 /6`), as the reader's `Texts::para` reads them:
//! [`Sheets`] whose attributes are in key 5 and whose base is in key 6, as a paragraph run's are. The
//! character attributes a style gives type are in key 32 of its attributes, with the keys of a
//! character sheet's: `Texts::para_characters` reads them.

use serde_json::{Map, Value, json};
use vectorcraft_doc::{HyphenationOptions, JustificationOptions, Kinsoku, ParaStyle, TabStop, TextStyleDef};

use super::sheets::{Attributes, Sheets, copy, overlaid, resource};
use super::{MAX_LENGTH, MOJIKUMI, SINGLE_WORD, TextDoc, V, dict, held_para, hyphenation_entries, justification_entries, tab_entry};
use crate::import::{MAX_PARA_STYLE_TABS, NORMAL_PARA_STYLE};

/// What the text document leaves out of the document's paragraph styles.
pub(in crate::ai_editing) const PARAGRAPH_STYLES: &str = "attributes of paragraph styles other than alignment, indents, space before and after, hyphenation on or off and its options, justification spacing and auto leading, Single Word Justification, tab stops with their leaders (the first eight characters, without control characters) and decimal characters (up to the number the editing data has for styles), right-to-left direction, Kinsoku set, Kinsoku Shori Type, Burasagari, Bunri-Kinshi, Kurikaeshi Moji Shori, Roman Hanging Punctuation, the Single-line or Every-line Composer (Standard or Middle Eastern & South Asian), built-in Mojikumi set and the character attributes that the editing data has for character styles, and paragraph styles without a name, with the name of an earlier one, with a name longer than 256 bytes, past the 4,095th or, with their fonts, past the size the editing data has for styles are left out of the editing data for other apps; a font family or a font style set alone also sets the inherited other, and a stroke set without a weight also sets the inherited weight";

/// The keys of a paragraph style's sheet: its attributes and the sheet it is based on.
const ATTRIBUTES: u32 = 5;
const BASED_ON: u32 = 6;

/// The key of the tab stops.
const TABS: u32 = 30;

/// The key of the character attributes a style gives type ([`TextDoc::set_para_characters`]).
pub(super) const CHARACTERS: u32 = 32;

/// The key of right-to-left direction, which a paragraph's attributes hold only when it is on.
const RIGHT_TO_LEFT: u32 = 33;

/// The paragraph styles of a document as the text document's sheets.
pub(super) struct ParaSheets(pub(super) Sheets);

impl Default for ParaSheets {
    fn default() -> Self {
        Self::of(&[], |_| 1.0, |_| true)
    }
}

impl ParaSheets {
    /// The sheets of the document's paragraph styles `defs`, the lengths of each in units of
    /// `scale` of its name document points. A style whose sheet `room` has no room for
    /// ([`TextDoc::style_room`]) is left out.
    pub(super) fn of(defs: &[TextStyleDef], scale: impl Fn(&str) -> f64, mut room: impl FnMut(&V) -> bool) -> Self {
        let mut normals = defs.iter().filter(|d| d.name == NORMAL_PARA_STYLE);
        let at = scale(NORMAL_PARA_STYLE);
        // The character attributes the styles give type are added later, with a report of their own
        // ([`TextDoc::set_para_characters`]).
        let base = ParaStyle::default();
        let (mut normal, _, mut held) = normals.next().map_or((base.clone(), Map::new(), true), |d| defined(&base, &d.attrs, at));
        // The attributes of Normal, and those its sheet writes: left-to-right is the key left out.
        let sheet = |normal: &ParaStyle| {
            let whole = attributes(normal, &normal.tabs, at);
            let own: Attributes = whole.iter().filter(|(k, v)| *k != RIGHT_TO_LEFT || matches!(v, V::Int(1))).map(copy).collect();
            (whole, own)
        };
        let (mut whole, mut own) = sheet(&normal);
        if !room(&resource(NORMAL_PARA_STYLE, &own, ATTRIBUTES, None)) {
            // Without room for Normal's tab stops, it has none. Its other attributes are a few numbers,
            // the first of the paragraph styles' to be counted.
            held &= normal.tabs.is_empty();
            normal.tabs.clear();
            (whole, own) = sheet(&normal);
            room(&resource(NORMAL_PARA_STYLE, &own, ATTRIBUTES, None));
        }
        let mut sheets = Sheets::normal(NORMAL_PARA_STYLE, own, whole, !held || normals.next().is_some());
        // The stops the reader still reads of the styles, each style counted with those of Normal it has.
        let mut stops = MAX_PARA_STYLE_TABS.saturating_sub(normal.tabs.len());
        sheets.add(defs.iter().filter(|d| d.name != NORMAL_PARA_STYLE), |d| {
            let at = scale(&d.name);
            let (mut style, mut set, mut held) = defined(&normal, &d.attrs, at);
            if style.tabs.len() > stops && set.remove("tabs").is_some() {
                (style.tabs, held) = (normal.tabs.clone(), false);
            }
            let left = stops.checked_sub(style.tabs.len())?;
            let mut own = attributes(&style, &style.tabs, at);
            own.extend(unset(&own));
            // A single word's left or right alignment is written the other way round in a right-to-left
            // paragraph, so a style with another direction than Normal's sets it too.
            let turned = |k: u32, v: &V| k == SINGLE_WORD && matches!(v, V::Int(0 | 1)) && style.direction != normal.direction;
            own.retain(|(k, v)| sets(&set, *k) || turned(*k, v));
            own.sort_by_key(|(k, _)| *k);
            room(&resource(&d.name, &own, ATTRIBUTES, Some(BASED_ON))).then(|| {
                stops = left;
                (own, held)
            })
        });
        Self(sheets)
    }

    /// Whether the document has paragraph styles of its own: a named one, or a Normal that isn't
    /// the app's.
    pub(super) fn any(&self) -> bool {
        let new_type = attributes(&ParaStyle::default(), &[], 1.0);
        // The options and tab stops a Normal without their keys leaves at the values of `unset`.
        self.0.any()
            || self.0.own(0, CHARACTERS).is_some()
            || !new_type.iter().all(|(k, v)| self.0.gives(0, *k, v))
            || unset(&new_type).iter().any(|(k, v)| self.0.sets(0, *k) && !self.0.gives(0, *k, v))
    }

    /// The place of the sheet a paragraph styled `p` names: Normal's for one in no style that is
    /// written.
    pub(super) fn place(&self, p: &ParaStyle) -> usize {
        self.0.place(p.style_name.as_deref()).unwrap_or(0)
    }

    /// The sheet a paragraph styled `p` names and the attributes its run keeps at `scale`, with the
    /// tab stops `tabs` ([`super::held_tabs`]): those that differ from its style's, or all of them for
    /// a paragraph in no style that is written. Type scaled by its matrix has the scale put into its
    /// lengths, so its paragraphs keep the lengths their style sets as their own, and the style stays
    /// at the size it is defined at. An attribute at the value of a paragraph without its key
    /// ([`unset`]) is written where the paragraph's sheet, Normal's for one in no style, sets another
    /// value. `None` for the tab stops leaves a paragraph with stops those of its sheet.
    pub(super) fn run(&self, p: &ParaStyle, tabs: Option<&[TabStop]>, scale: f64) -> (V, usize) {
        let place = self.0.place(p.style_name.as_deref());
        let at = place.unwrap_or(0);
        let mut own = attributes(p, tabs.unwrap_or_default(), scale);
        let without_key = unset(&own);
        own.retain(|(k, v)| (place.is_none() && *k != RIGHT_TO_LEFT) || !self.0.gives(at, *k, v));
        own.extend(without_key.into_iter().filter(|(k, v)| self.0.sets(at, *k) && !self.0.gives(at, *k, v)));
        own.retain(|(k, _)| tabs.is_some() || p.tabs.is_empty() || *k != TABS);
        own.sort_by_key(|(k, _)| *k);
        (dict(own), at)
    }

    /// Does the run of a paragraph styled `p` with the tab stops `tabs` hold them at `scale`
    /// ([`Self::run`])? One in a style that is written, with that style's stops, has them from its sheet.
    pub(super) fn writes_tabs(&self, p: &ParaStyle, tabs: &[TabStop], scale: f64) -> bool {
        let given = |at: usize| {
            let (key, stops) = tab_entry(tabs, scale);
            self.0.gives(at, key, &stops)
        };
        !tabs.is_empty() && !self.0.place(p.style_name.as_deref()).is_some_and(given)
    }

    /// The sheets as the resources of the text document.
    pub(super) fn resources(&self) -> Vec<V> {
        self.0.resources(ATTRIBUTES, Some(BASED_ON))
    }
}

/// Every paragraph attribute of `p` at `scale`, with the tab stops `tabs`, as the text document holds
/// it, its direction too when it is left-to-right (which the reader takes from any value but 1).
fn attributes(p: &ParaStyle, tabs: &[TabStop], scale: f64) -> Attributes {
    let V::Dict(mut d) = TextDoc::para_features(p, tabs, scale) else { return vec![] };
    if !d.iter().any(|(k, _)| *k == RIGHT_TO_LEFT) {
        d.push((RIGHT_TO_LEFT, V::Int(0)));
    }
    d
}

/// The attributes that `features` leaves out of a paragraph or style ([`TextDoc::para_features`]), at
/// the values paragraphs without their keys have: the default justification options (7, 17 to 20) and
/// hyphenation options (10 to 15), no Mojikumi set (28) and no tab stops (30).
pub(super) fn unset(features: &[(u32, V)]) -> Attributes {
    // Full Justify is the same in either direction.
    justification_entries(&JustificationOptions::default(), false)
        .into_iter()
        .chain(hyphenation_entries(&HyphenationOptions::default(), 1.0))
        .chain([(MOJIKUMI, V::Name("nil")), tab_entry(&[], 1.0)])
        .filter(|(k, _)| !features.iter().any(|(f, _)| f == k))
        .collect()
}

/// Does a style that sets the attributes `attrs` set the text document's attribute `key`? A key
/// that no attribute is listed for is always set. A right-to-left paragraph's alignment is written
/// the other way round, so its direction sets both.
fn sets(attrs: &Map<String, Value>, key: u32) -> bool {
    let names: &[&str] = match key {
        0 => &["justify", "direction"],
        1 => &["first_line_indent"],
        2 => &["left_indent"],
        3 => &["right_indent"],
        4 => &["space_before"],
        5 => &["space_after"],
        7 | 17..=SINGLE_WORD => &["justification"],
        9 => &["hyphenate"],
        10..=15 => &["hyphenation"],
        21 => &["roman_hanging"],
        23 => &["bunri_kinshi"],
        24 => &["burasagari"],
        25 => &["kinsoku_type"],
        26 => &["kurikaeshi_moji_shori"],
        29 | 35 => &["composer"],
        27 => &["kinsoku", "kinsoku_set"],
        MOJIKUMI => &["mojikumi", "mojikumi_set"],
        TABS => &["tabs"],
        RIGHT_TO_LEFT => &["direction"],
        _ => return true,
    };
    names.iter().any(|n| attrs.contains_key(*n))
}

/// The paragraph attributes of a style that sets `attrs` over `base`, as the text document holds
/// them, those of `attrs` its sheet sets, and whether it holds all of them. An attribute whose value
/// can't be read and a length the reader doesn't read aren't set: they are `base`'s. Auto
/// alignment, which new type has, counts as held though it reads back as Left: only right-to-left
/// type is set differently, and the save reports the paragraphs of such type themselves
/// ([`super::loses`]).
fn defined(base: &ParaStyle, attrs: &Map<String, Value>, scale: f64) -> (ParaStyle, Map<String, Value>, bool) {
    let all = base.style_attrs();
    let mut set: Map<String, Value> = attrs.iter().filter(|(k, _)| all.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let known = set.len() == attrs.len();
    // A custom Kinsoku set is kept with the Hard set for apps without it.
    if !attrs.contains_key("kinsoku") && attrs.get("kinsoku_set").is_some_and(|s| !s.is_null()) {
        set.insert("kinsoku".into(), json!(Kinsoku::Hard));
    }
    let read = |set: &Map<String, Value>| overlaid(base, &all, set, |v| serde_json::from_value(v).ok());
    let (mut style, readable) = read(&set);
    if !readable {
        set.retain(|k, v| read(&Map::from_iter([(k.clone(), v.clone())])).1);
    }
    let mut held = known && readable;
    for (key, v, or) in [
        ("left_indent", &mut style.left_indent, base.left_indent),
        ("right_indent", &mut style.right_indent, base.right_indent),
        ("first_line_indent", &mut style.first_line_indent, base.first_line_indent),
        ("space_before", &mut style.space_before, base.space_before),
        ("space_after", &mut style.space_after, base.space_after),
    ] {
        let written = *v / scale;
        if set.contains_key(key) && (!written.is_finite() || written.abs() >= MAX_LENGTH) {
            (*v, held) = (or, false);
            set.remove(key);
        }
    }
    // A style can be for type in any script, Hangul too.
    let mut kept = held_para(&style, true, None, scale);
    // Tab stops and hyphenation options that the style doesn't set are in `base`'s sheet, which holds
    // them at its own scale.
    if !set.contains_key("tabs") {
        kept.tabs.clone_from(&style.tabs);
    }
    if !set.contains_key("hyphenation") {
        kept.hyphenation.clone_from(&style.hyphenation);
    }
    let held = held && kept == style;
    (kept, set, held)
}
