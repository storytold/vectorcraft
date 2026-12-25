//! The paragraph styles of the text document (`/0 /6`), as the reader's `Texts::para` reads them:
//! [`Sheets`] whose attributes are in key 5 and whose base is in key 6, as a paragraph run's are.

use serde_json::{Map, Value, json};
use vectorcraft_doc::{Kinsoku, ParaStyle, TabStop, TextStyleDef};

use super::sheets::{Attributes, Sheets, copy, overlaid};
use super::{MAX_LENGTH, TextDoc, V, dict, held_para};
use crate::import::NORMAL_PARA_STYLE;

/// What the text document leaves out of the document's paragraph styles.
pub(in crate::ai_editing) const PARAGRAPH_STYLES: &str = "attributes of paragraph styles other than alignment, indents, space before and after, hyphenation on or off, right-to-left direction, Kinsoku set, Kinsoku Shori Type, Burasagari and Bunri-Kinshi, and paragraph styles without a name, with the name of an earlier one, with a name longer than 256 bytes or past the 4,095th are left out of the editing data for other apps";

/// The key of right-to-left direction, which a paragraph's attributes hold only when it is on.
const RIGHT_TO_LEFT: u32 = 33;

/// The paragraph styles of a document as the text document's sheets.
pub(super) struct ParaSheets(pub(super) Sheets);

impl Default for ParaSheets {
    fn default() -> Self {
        Self::of(&[], |_| 1.0)
    }
}

impl ParaSheets {
    /// The sheets of the document's paragraph styles `defs`, the lengths of each in units of
    /// `scale` of its name document points.
    pub(super) fn of(defs: &[TextStyleDef], scale: impl Fn(&str) -> f64) -> Self {
        let mut normals = defs.iter().filter(|d| d.name == NORMAL_PARA_STYLE);
        let at = scale(NORMAL_PARA_STYLE);
        // The sheets hold no character attributes.
        let sheet = |d: &TextStyleDef, base: &ParaStyle, at: f64| {
            let (style, held) = defined(base, &d.attrs, at);
            (style, held && d.char_attrs.is_empty())
        };
        let (normal, held) = normals.next().map_or((ParaStyle::default(), true), |d| sheet(d, &ParaStyle::default(), at));
        let whole = attributes(&normal, &[], at);
        // Left-to-right is the key left out.
        let own = whole.iter().filter(|(k, v)| *k != RIGHT_TO_LEFT || matches!(v, V::Int(1))).map(copy).collect();
        let mut sheets = Sheets::normal(NORMAL_PARA_STYLE, own, whole, !held || normals.next().is_some());
        sheets.add(defs.iter().filter(|d| d.name != NORMAL_PARA_STYLE), |d| {
            let at = scale(&d.name);
            let (style, held) = sheet(d, &normal, at);
            (attributes(&style, &[], at).into_iter().filter(|(k, _)| sets(&d.attrs, *k)).collect(), held)
        });
        Self(sheets)
    }

    /// Whether the document has paragraph styles of its own: a named one, or a Normal that isn't
    /// the app's.
    pub(super) fn any(&self) -> bool {
        self.0.any() || !attributes(&ParaStyle::default(), &[], 1.0).iter().all(|(k, v)| self.0.gives(0, *k, v))
    }

    /// The sheet a paragraph styled `p` names and the attributes its run keeps at `scale`, with the
    /// tab stops `tabs` ([`super::held_tabs`]): those that differ from its style's, or all of them for
    /// a paragraph in no style that is written. Type scaled by its matrix has the scale put into its
    /// lengths, so its paragraphs keep the lengths their style sets as their own, and the style stays
    /// at the size it is defined at.
    pub(super) fn run(&self, p: &ParaStyle, tabs: &[TabStop], scale: f64) -> (V, usize) {
        let place = self.0.place(p.style_name.as_deref());
        let at = place.unwrap_or(0);
        let mut own = attributes(p, tabs, scale);
        own.retain(|(k, v)| (place.is_none() && *k != RIGHT_TO_LEFT) || !self.0.gives(at, *k, v));
        (dict(own), at)
    }

    /// The sheets as the resources of the text document.
    pub(super) fn resources(&self) -> Vec<V> {
        self.0.resources(5, Some(6))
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
        9 => &["hyphenate"],
        23 => &["bunri_kinshi"],
        24 => &["burasagari"],
        25 => &["kinsoku_type"],
        27 => &["kinsoku", "kinsoku_set"],
        RIGHT_TO_LEFT => &["direction"],
        _ => return true,
    };
    names.iter().any(|n| attrs.contains_key(*n))
}

/// The paragraph attributes of a style that sets `attrs` over `base`, as the text document holds
/// them, and whether it holds all of them. An attribute whose value can't be read keeps `base`'s,
/// and a length the reader doesn't read is 0. Auto alignment, which new type has, counts as held
/// though it reads back as Left: only right-to-left type is set differently, and the save reports
/// the paragraphs of such type themselves ([`super::loses`]).
fn defined(base: &ParaStyle, attrs: &Map<String, Value>, scale: f64) -> (ParaStyle, bool) {
    let all = base.style_attrs();
    let mut set: Map<String, Value> = attrs.iter().filter(|(k, _)| all.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let known = set.len() == attrs.len();
    // A custom Kinsoku set is kept with the Hard set for apps without it.
    if !attrs.contains_key("kinsoku") && attrs.get("kinsoku_set").is_some_and(|s| !s.is_null()) {
        set.insert("kinsoku".into(), json!(Kinsoku::Hard));
    }
    let (mut style, readable) = overlaid(base, &all, &set, |v| serde_json::from_value(v).ok());
    let mut held = known && readable;
    for v in [&mut style.left_indent, &mut style.right_indent, &mut style.first_line_indent, &mut style.space_before, &mut style.space_after] {
        let written = *v / scale;
        if !written.is_finite() || written.abs() >= MAX_LENGTH {
            (*v, held) = (0.0, false);
        }
    }
    // A style can be for type in any script, Hangul too.
    let kept = held_para(&style, true, None);
    let held = held && kept == style;
    (kept, held)
}
