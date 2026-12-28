//! The style sheets of the text document (`/0 /5` character styles, `/0 /6` paragraph styles), as the
//! reader's `style_names` reads them: a sheet for the Normal style, then one for each named style of
//! the document. A sheet holds its name (`/0`), the attributes its style sets and, for a paragraph
//! style, the sheet it is based on (Normal). A run names its style's sheet by its place in the list
//! and keeps the attributes that differ from it.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};
use vectorcraft_doc::{Document, NodeKind, TextStyleDef};

use super::{V, clone_v, dict, story_scale};
use crate::import::{MAX_STYLE_NAME_BYTES, MAX_TEXT_SHEETS, NORMAL_CHAR_STYLE, NORMAL_PARA_STYLE, linked_own_scales};

/// The keys and values of a style's attributes.
pub(super) type Attributes = Vec<(u32, V)>;

/// A style as its sheet.
struct Sheet {
    name: String,
    /// The attributes the sheet writes: those its style sets.
    own: Attributes,
    /// The attributes of type in the style, Normal's for those the style doesn't set.
    whole: Attributes,
}

/// The styles of a document as the text document's sheets, Normal first.
pub(super) struct Sheets {
    sheets: Vec<Sheet>,
    /// The place of each named style in `sheets`.
    places: HashMap<String, usize>,
    /// The keys of the attributes that other sheets give type under these ones, as paragraph styles do
    /// under character styles, by the places of those sheets. Empty where they give none.
    pub(super) under: Vec<Vec<u32>>,
    /// The document's styles have something the sheets leave out.
    pub(super) lost: bool,
}

impl Sheets {
    /// The sheet of the Normal style, called `name`, which writes `own` and gives type `whole`.
    pub(super) fn normal(name: &str, own: Attributes, whole: Attributes, lost: bool) -> Self {
        Self { sheets: vec![Sheet { name: name.into(), own, whole }], places: HashMap::new(), under: vec![], lost }
    }

    /// The sheets of the styles `defs` after Normal's, `sheet` giving the attributes a style sets
    /// and whether they are all of the style's, or `None` for a style the text document has no room
    /// for ([`super::TextDoc::style_room`]), which is left out. Of styles that share a name, only
    /// the first, the one the app applies, can be written: without room for it, none of them is. The
    /// reader keeps no style whose name is on two sheets.
    pub(super) fn add<'d>(
        &mut self,
        defs: impl Iterator<Item = &'d TextStyleDef>,
        mut sheet: impl FnMut(&TextStyleDef) -> Option<(Attributes, bool)>,
    ) {
        // The names met, those of styles left out as well: a later style of the name isn't the one the
        // app applies.
        let mut met = HashSet::new();
        for def in defs {
            let named = !def.name.is_empty() && def.name.len() <= MAX_STYLE_NAME_BYTES && met.insert(def.name.as_str());
            if !named || self.sheets.len() >= MAX_TEXT_SHEETS {
                self.lost = true;
                continue;
            }
            let Some((own, held)) = sheet(def) else {
                self.lost = true;
                continue;
            };
            let whole = over(self.sheets.first().map_or(&[], |s| &s.whole), &own);
            self.lost |= !held;
            self.places.insert(def.name.clone(), self.sheets.len());
            self.sheets.push(Sheet { name: def.name.clone(), own, whole });
        }
    }

    /// Has the document named styles?
    pub(super) fn any(&self) -> bool {
        self.sheets.len() > 1
    }

    /// Is the style named `name` written?
    pub(super) fn holds(&self, name: &str) -> bool {
        self.places.contains_key(name)
    }

    /// The place of the sheet named `name`, when it is written: Normal's is 0.
    pub(super) fn place(&self, name: Option<&str>) -> Option<usize> {
        self.places.get(name?).copied()
    }

    /// Does the style of sheet `at`, or Normal under it, set attribute `key`?
    pub(super) fn sets(&self, at: usize, key: u32) -> bool {
        self.sheets.get(at).is_some_and(|s| s.whole.iter().any(|(k, _)| *k == key))
    }

    /// Does type in the style of sheet `at` have the value `v` of attribute `key`, as they are
    /// written?
    pub(super) fn gives(&self, at: usize, key: u32, v: &V) -> bool {
        self.sheets.get(at).is_some_and(|s| s.whole.iter().any(|(k, own)| *k == key && same(own, v)))
    }

    /// The names of the sheets, by their places.
    pub(super) fn names(&self) -> Vec<String> {
        self.sheets.iter().map(|s| s.name.clone()).collect()
    }

    /// The value of attribute `key` that the sheet at `at` writes.
    pub(super) fn own(&self, at: usize, key: u32) -> Option<&V> {
        value(&self.sheets.get(at)?.own, key)
    }

    /// The value of attribute `key` that type in no named style has from the Normal sheet.
    pub(super) fn normal_value(&self, key: u32) -> Option<&V> {
        value(&self.sheets.first()?.whole, key)
    }

    /// Writes `attribute` in the sheet at `at` too.
    pub(super) fn give(&mut self, at: usize, attribute: (u32, V)) {
        if let Some(s) = self.sheets.get_mut(at) {
            s.own.push(attribute);
            s.own.sort_by_key(|(k, _)| *k);
        }
    }

    /// The attributes the sheets write.
    pub(super) fn values(&self) -> impl Iterator<Item = &V> {
        self.sheets.iter().flat_map(|s| s.own.iter().map(|(_, v)| v))
    }

    /// The values of attribute `key` that the sheets write.
    pub(super) fn written(&self, key: u32) -> impl Iterator<Item = &V> {
        self.sheets.iter().flat_map(move |s| s.own.iter().filter(move |(k, _)| *k == key).map(|(_, v)| v))
    }

    /// The sheets as resources of the text document, their attributes in key `attributes` and, with
    /// `based_on`, the sheet they are based on in that key.
    pub(super) fn resources(&self, attributes: u32, based_on: Option<u32>) -> Vec<V> {
        self.sheets.iter().enumerate().map(|(i, s)| resource(&s.name, &s.own, attributes, based_on.filter(|_| i > 0))).collect()
    }
}

/// The value of attribute `key` among `attributes`.
pub(super) fn value(attributes: &[(u32, V)], key: u32) -> Option<&V> {
    attributes.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// Are `a` and `b` written the same? Lists of different lengths are not looked into, so a paragraph
/// without tab stops costs nothing against a style with many.
pub(super) fn same(a: &V, b: &V) -> bool {
    let written = |v: &V| {
        let mut out = vec![];
        v.write(&mut out);
        out
    };
    match (a, b) {
        (V::List(a), V::List(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (V::Dict(a), V::Dict(b)) => a.len() == b.len() && a.iter().zip(b).all(|((j, a), (k, b))| j == k && same(a, b)),
        _ => written(a) == written(b),
    }
}

/// The sheet called `name` that writes `own`, as [`Sheets::resources`] gives it.
pub(super) fn resource(name: &str, own: &Attributes, attributes: u32, based_on: Option<u32>) -> V {
    let mut d = vec![(0, V::Str(name.into())), (attributes, dict(own.iter().map(copy).collect()))];
    d.extend(based_on.map(|k| (k, V::Int(0))));
    d.sort_by_key(|(k, _)| *k);
    dict(d)
}

/// Points of the document to a unit of the canvas for the lengths of its text styles. On a large
/// canvas a style is at the document's size, unlike its art. A document read beside the PDF part of
/// a large canvas file has type in the canvas's units, drawn larger by its matrix, and the named
/// styles that type is in are in those units too. Such type has the canvas's scale in its matrix and
/// type made at the document's size has none, so type scaled by neither (scaled by its matrix since)
/// doesn't say which of the two its styles are. Type in a symbol's art is written at its own size, and
/// keeps the lengths in which that differs from its styles: it doesn't change their scale, neither here
/// nor in the reader.
pub(super) struct StyleScales {
    canvas: f64,
    /// The name of the Normal style of these styles.
    normal: &'static str,
    /// The scale of each style that type of the document is in.
    linked: HashMap<String, f64>,
}

impl StyleScales {
    /// The scales of the character styles of `doc`, or else its paragraph styles, on a canvas of
    /// `canvas` points of the document a unit; its art is in units of the canvas already. A style
    /// only type at another scale is in is in the canvas's units where other type of the document is,
    /// which only a document read in them has, and else at the document's size.
    pub(super) fn of(doc: &Document, canvas: f64, character: bool) -> Self {
        let (mut texts, mut unsure) = (vec![], vec![]);
        if canvas != 1.0 {
            doc.walk(|n| {
                if let NodeKind::Text(t) = &n.kind {
                    let scale = story_scale(t);
                    match [1.0, canvas].into_iter().find(|s| (scale / s - 1.0).abs() < 1e-6) {
                        Some(s) => texts.push((s, &**t)),
                        None => unsure.push(&**t),
                    }
                }
            });
        }
        let opened = if texts.iter().any(|(s, _)| *s == 1.0) { 1.0 } else { canvas };
        let mut linked = linked_own_scales(unsure.into_iter().map(|t| (opened, t)), character);
        linked.extend(linked_own_scales(texts, character));
        Self { canvas, normal: if character { NORMAL_CHAR_STYLE } else { NORMAL_PARA_STYLE }, linked }
    }

    /// The scale of the style named `name`.
    pub(super) fn scale(&self, name: &str) -> f64 {
        self.linked.get(name).copied().filter(|_| name != self.normal).unwrap_or(self.canvas)
    }
}

pub(super) fn copy((k, v): &(u32, V)) -> (u32, V) {
    (*k, clone_v(v))
}

/// The attributes `base` with those of `own` in their place.
pub(super) fn over(base: &[(u32, V)], own: &[(u32, V)]) -> Attributes {
    let mut all: Attributes = base.iter().filter(|(k, _)| !own.iter().any(|(o, _)| o == k)).chain(own).map(copy).collect();
    all.sort_by_key(|(k, _)| *k);
    all
}

/// The attributes `all` with those of `set` over them, and whether every one of `set` can be read:
/// one that can't keeps the value of `all`. `base` is `all` as `parse` reads it.
pub(super) fn overlaid<T: Clone>(base: &T, all: &Map<String, Value>, set: &Map<String, Value>, parse: fn(Value) -> Option<T>) -> (T, bool) {
    let read = |all: &Map<String, Value>| parse(Value::Object(all.clone()));
    let mut whole = all.clone();
    whole.extend(set.clone());
    if let Some(style) = read(&whole) {
        return (style, true);
    }
    let (mut style, mut all) = (base.clone(), all.clone());
    for (k, v) in set {
        let mut with = all.clone();
        with.insert(k.clone(), v.clone());
        if let Some(s) = read(&with) {
            (style, all) = (s, with);
        }
    }
    (style, false)
}
