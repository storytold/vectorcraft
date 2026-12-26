//! The import scan reads optional content groups, their states and nesting, and marked content group membership.
//! It also reads path and text overprint parameters, Separation and DeviceN ink names, image transfer
//! functions, and font names from the PDF.
//!
//! hayro-interpret reports a marked-content sequence by its tag alone and skips the content of
//! groups that are off. So each page's content is walked here in the interpreter's order (page
//! content, then form XObjects as they are drawn, skipping what it skips): the k-th `BDC`/`BMC` it
//! reports is the k-th one found here (its tag checks that), and the k-th path it fills or strokes
//! is the k-th one painted here (the page's count checks that). It reports a form or image with a
//! group of its own by its dictionary, unless it can't read it. To import content that is off as
//! hidden layers, [`all_on`] gives the file an update that turns every group on.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use siphasher::sip128::{Hasher128, SipHasher13};

use craft::pdf::interpret::font::Glyph;
use craft::pdf::interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint, PathDrawMode, SoftMask,
};
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::content::TypedIter;
use craft::pdf::syntax::content::ops::TypedInstruction;
use craft::pdf::syntax::object::{Array, Dict, FromBytes, MaybeRef, Name, Number, Object, ObjectIdentifier, Stream, dict_or_stream};
use craft::pdf::syntax::page::{Page, Resources};
use kurbo::{Affine, BezPath, Rect};

use crate::PdfError;
use crate::import_color::ink_names;

/// The interpreter's limit on nested form XObjects.
pub(crate) const MAX_DEPTH: u32 = 50;

/// The most graphics states saved at once (PDF's own limit for nesting is 28; files nest far deeper).
pub(crate) const MAX_STATES: usize = 65_536;
/// The interpreter's limit on saved graphics states.
const MAX_INTERPRETER_SAVED_STATES: usize = 4_096;
/// The interpreter's limit on forms drawn within forms on a page.
const MAX_INTERPRETER_NESTED_PAINTS: usize = 50_000;
/// The most content operators walked per page (a guard against forms drawn within each other
/// many times over): the art past it can't be told apart by group. A drawing of a million paths
/// takes a few million; the walk reads about 15 million a second, twice as fast as the
/// interpreter draws them.
const MAX_OPS: usize = 64_000_000;
/// The most bytes of form XObject content walked per page, a form drawn again counted again:
/// [`MAX_OPS`] guards content that is mostly operators, this content that isn't (a form of long
/// strings, inline image data or spaces). An operator takes some 10 to 40 bytes (a curve's six
/// numbers about 40), so a page of ordinary content within `MAX_OPS` walks up to about this much;
/// a page that draws a form decoding to 64 MiB a thousand times (#3569, which hung) stops at its
/// 33rd reading. The interpreter reads every form again too, and nothing else bounds what it
/// decodes. (2 GiB: within a 32-bit `usize`, for the web build.)
const MAX_FORM_CONTENT: usize = 2 << 30;
/// The most marked-content sequences noted per page (24 bytes each): past it the rest of the
/// page isn't told apart either.
const MAX_TAGS: usize = 4_000_000;
/// The most groups read.
const MAX_GROUPS: usize = 10_000;
/// Match the interpreter's ordinary content window and maximum incomplete instruction.
const CONTENT_WINDOW: usize = 64 << 10;
const MAX_WINDOW: usize = 256 << 20;
/// The most Separation and DeviceN inks noted per page.
const MAX_INKS: usize = 4096;
/// The most named image declarations kept by nested diagnostic reads on one page.
const MAX_NESTED_IMAGE_NOTES: usize = 1 << 17;
/// The most changes of ink noted per page in the paths, and in the text (24 bytes each).
const MAX_INK_CHANGES: usize = 2_000_000;
/// The most painted paths per page whose see-through text before them is noted (24 bytes each), and
/// the most stretches of paths the interpreter may not draw. On a page with more of the first, all
/// of the text is told as one.
const MAX_SEE_THROUGH_RUNS: usize = 2_000_000;
/// The most stretches of see-through text compared for each glyph.
const MAX_RUNS_COMPARED: usize = 64;
/// The deepest layers nest in the configuration's `/Order`.
pub(crate) const MAX_NESTING: usize = 32;

/// An optional content group: a layer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ocg {
    pub name: String,
    /// On in the file's default configuration (shown by viewers).
    pub on: bool,
    /// Printed (its print usage isn't off).
    pub print: bool,
    pub locked: bool,
    /// The group it is listed under in the layer order (a sublayer of it).
    pub parent: Option<usize>,
}

/// How a viewer treats marked content: by the states of the groups that mark it and the content round
/// it, wherever the layer order lists those groups.
#[derive(Clone, Copy)]
struct Seen {
    shows: bool,
    /// It shows and prints.
    prints: bool,
}

/// The file's optional content groups.
#[derive(Default)]
pub(crate) struct Ocgs {
    pub list: Vec<Ocg>,
    index: HashMap<ObjectIdentifier, usize>,
    catalog_ids: HashSet<ObjectIdentifier>,
    /// The groups that are off (as the interpreter decides it).
    off: HashSet<ObjectIdentifier>,
    /// The groups whose view state applies when the file opens (an `/AS` entry for viewing).
    view_overrides: HashMap<ObjectIdentifier, bool>,
    /// The groups placed in the layer order.
    placed: HashSet<usize>,
    /// A group is off or doesn't print: a layer can show or print art where the file doesn't, or the
    /// other way round.
    withholds: bool,
    /// The layers added at the end of [`Self::list`] for art that its group's own layer would show or
    /// print wrongly ([`Self::layer_for`]), by the group, the layer they are nested in, and whether
    /// they print.
    copies: HashMap<(usize, Option<usize>, bool), usize>,
    /// The group of each of [`Self::copies`].
    copied: HashMap<usize, usize>,
    /// What [`Self::layer_for`] found for each group, with whether its art prints.
    layers: HashMap<(usize, bool), usize>,
    /// The ancestors [`Self::layer_for`] skips for each returned layer, outermost first.
    left_out: HashMap<usize, Vec<usize>>,
}

impl Ocgs {
    /// The groups listed in the catalog's `/OCProperties`, with their default states.
    pub fn read(pdf: &Pdf) -> Self {
        let mut o = Self::default();
        let xref = pdf.xref();
        let Some(props) = xref.get::<Dict<'_>>(xref.root_id()).and_then(|c| c.get::<Dict<'_>>(b"OCProperties")) else {
            return o;
        };
        let config = props.get::<Dict<'_>>(b"D").unwrap_or_default();
        // The PDF has already passed the structural and object validation in pages.
        let refs = |d: &Dict<'_>, key: &[u8]| -> Vec<ObjectIdentifier> {
            d.get::<Array<'_>>(key)
                .map(|a| a.raw_iter().filter_map(|i| i.as_obj_ref()).map(ObjectIdentifier::from).take(MAX_GROUPS).collect())
                .unwrap_or_default()
        };
        let all = refs(&props, b"OCGs");
        o.catalog_ids.extend(all.iter().copied());
        if config.get::<Name<'_>>(b"BaseState").is_some_and(|n| n.as_ref() == b"OFF") {
            o.off.extend(all.iter().copied());
        }
        for id in refs(&config, b"ON") {
            o.off.remove(&id);
        }
        o.off.extend(refs(&config, b"OFF"));
        o.view_overrides = view_overrides(&config, xref);
        for (&id, &on) in &o.view_overrides {
            if on {
                o.off.remove(&id);
            } else {
                o.off.insert(id);
            }
        }
        let locked: HashSet<_> = refs(&config, b"Locked").into_iter().collect();
        for id in all {
            if let Some(d) = xref.get::<Dict<'_>>(id) {
                o.add(id, &d, locked.contains(&id));
            }
        }
        if let Some(order) = config.get::<Array<'_>>(b"Order") {
            o.nest(&order, None, 0, xref, &mut 0);
        }
        o
    }

    /// The layer for art marked with group `g` that is `seen` so (an index into [`Self::list`]). In a
    /// document, a layer that is hidden or doesn't print is so with its sublayers. The layer order
    /// alone has no such effect: it only says how a viewer lists the groups (ISO 32000-1, 8.11.4.3).
    /// So art that shows leaves out the layers above it that are hidden, and art that prints those
    /// that don't print: a copy of its layer is nested in the layers left, in the same order. Art
    /// that is hidden by the content it is in stays in the group's own layer, and art that content
    /// keeps from printing goes to a copy that doesn't print, unless a layer round it doesn't.
    fn layer_for(&mut self, g: usize, seen: Seen) -> usize {
        let Some(group) = self.list.get(g).filter(|group| seen.shows && group.on) else { return g };
        let prints = seen.prints;
        if let Some(&layer) = self.layers.get(&(g, prints)) {
            return layer;
        }
        let mut chain = vec![g];
        let mut above = group.parent;
        for _ in 0..=MAX_NESTING {
            let Some((i, layer)) = above.and_then(|i| Some((i, self.list.get(i)?))) else { break };
            chain.push(i);
            above = layer.parent;
        }
        let mut parent = None;
        let mut printing = true;
        let mut left_out = Vec::new();
        for &i in chain.iter().rev() {
            let Some(layer) = self.list.get(i) else { continue };
            if !layer.on || (i != g && prints && !layer.print) {
                left_out.push(i);
                continue;
            }
            // Art marked with a membership dictionary can print where its first group doesn't.
            let print = if i == g && printing { prints } else { layer.print };
            printing &= layer.print;
            parent = Some(if layer.parent == parent && layer.print == print { i } else { self.copy_under(i, parent, print) });
        }
        // The group itself is on, so the chain ends in its layer.
        let layer = parent.unwrap_or(g);
        if !left_out.is_empty() {
            self.left_out.entry(layer).or_insert(left_out);
        }
        self.layers.insert((g, prints), layer);
        layer
    }

    /// The ancestors left out of this layer's nesting, outermost first.
    pub fn left_out(&self, layer: usize) -> &[usize] {
        self.left_out.get(&layer).map_or(&[], Vec::as_slice)
    }

    /// The copy of layer `i` nested in layer `parent`, that prints when `print`. A group has at most
    /// three: in the layers that print, and in all that show, printing or not.
    fn copy_under(&mut self, i: usize, parent: Option<usize>, print: bool) -> usize {
        if let Some(&copy) = self.copies.get(&(i, parent, print)) {
            return copy;
        }
        let Some(layer) = self.list.get(i).cloned() else { return i };
        self.list.push(Ocg { parent, print, ..layer });
        let copy = self.list.len() - 1;
        self.copies.insert((i, parent, print), copy);
        self.copied.insert(copy, i);
        copy
    }

    /// The group that layer `layer` stands for: itself, or the one it is a copy of.
    pub fn group_of_layer(&self, layer: usize) -> usize {
        self.copied.get(&layer).copied().unwrap_or(layer)
    }

    /// As many groups as are read ([`MAX_GROUPS`]), the copies of their layers left out.
    fn full(&self) -> bool {
        self.list.len().saturating_sub(self.copies.len()) >= MAX_GROUPS
    }

    /// Read the layer order `order` (listed under group `parent`): a group followed by an array
    /// lists that array's groups as its sublayers; an array starting with a label lists its
    /// groups under the label, which isn't a group (they go under `parent`). A group listed twice
    /// stays where it is first listed. `seen`: the entries read so far.
    fn nest(&mut self, order: &Array<'_>, parent: Option<usize>, depth: usize, xref: &craft::pdf::syntax::xref::XRef, seen: &mut usize) {
        let mut prev = None;
        let mut entries = order.raw_iter();
        while *seen < 4 * MAX_GROUPS {
            let Some(item) = entries.next() else { break };
            *seen += 1;
            let sub = match item {
                MaybeRef::Ref(r) => {
                    let id = ObjectIdentifier::from(r);
                    let sub = xref.get::<Array<'_>>(id);
                    if sub.is_none() {
                        prev = self.place(id, parent);
                    }
                    sub
                }
                MaybeRef::NotRef(o) => o.into_array(),
            };
            if let Some(sub) = sub
                && depth < MAX_NESTING
            {
                let label = matches!(sub.raw_iter().next(), Some(MaybeRef::NotRef(Object::String(_))));
                let under = prev.take().filter(|_| !label).or(parent);
                self.nest(&sub, under, depth + 1, xref, seen);
            }
        }
    }

    /// Put group `id` under `parent` in the layer order → its index, unless it isn't a group or
    /// is already placed. Each group is placed after its parent, so the nesting has no cycles.
    fn place(&mut self, id: ObjectIdentifier, parent: Option<usize>) -> Option<usize> {
        let i = *self.index.get(&id)?;
        let placed = self.placed.insert(i);
        let g = self.list.get_mut(i).filter(|_| placed)?;
        g.parent = parent;
        Some(i)
    }

    /// Note group `id` (its dictionary `d`) → its index.
    fn add(&mut self, id: ObjectIdentifier, d: &Dict<'_>, locked: bool) -> usize {
        if let Some(i) = self.index.get(&id) {
            return *i;
        }
        let name = d.get::<craft::pdf::syntax::object::String<'_>>(b"Name").map(|s| text_string(s.as_bytes())).unwrap_or_default();
        let print = usage(d, b"Print", b"PrintState") != Some(false);
        // A view state applies when the configuration says so on opening; an off one hides the
        // group all the same (it says how the group is meant to be seen).
        let on = usage(d, b"View", b"ViewState") != Some(false) && !self.off.contains(&id);
        self.withholds |= !on || !print;
        let name = if name.is_empty() { format!("Layer {}", self.list.len() + 1) } else { name };
        self.list.push(Ocg { name, on, print, locked, parent: None });
        self.index.insert(id, self.list.len() - 1);
        self.list.len() - 1
    }

    /// Does the interpreter leave out the art of some group (off in the default configuration)?
    pub fn skips_any(&self) -> bool {
        self.index.keys().any(|id| self.off.contains(id))
    }

    /// Have the interpreter draw the art of every group, whatever the file's configuration.
    pub(super) fn show_all(&self, settings: &mut InterpreterSettings) {
        settings.view_auto_state = false;
        settings.ocg_overrides = std::sync::Arc::new(self.index.keys().map(|id| (id.obj_number, id.gen_number, true)).collect());
    }

    pub(super) fn set_interpreter_visibility(&self, settings: &mut InterpreterSettings, all_on: bool) {
        // Use the same View overrides in the scan and the interpreter. An all-on copy has
        // no optional content configuration, including any View overrides from the original.
        settings.view_auto_state = false;
        if !all_on {
            settings.ocg_overrides = std::sync::Arc::new(self.view_overrides.iter().map(|(id, &on)| (id.obj_number, id.gen_number, on)).collect());
        }
    }

    /// The group content marked with `/OC` (`d`: the group or membership dictionary, `id` its
    /// object, `None` for a membership dictionary in place) belongs to: a membership dictionary's
    /// first group.
    fn group_of(&mut self, d: &Dict<'_>, id: Option<ObjectIdentifier>, xref: &craft::pdf::syntax::xref::XRef) -> Option<usize> {
        let Some(id) = id.filter(|_| !is_membership(d, id)) else {
            let first = d.get::<Array<'_>>(b"OCGs").and_then(|a| a.raw_iter().find_map(|i| i.as_obj_ref())).or_else(|| d.get_ref(b"OCGs"))?;
            let id = ObjectIdentifier::from(first);
            return self.note(id, &xref.get::<Dict<'_>>(id)?);
        };
        self.note(id, d)
    }

    /// The first group that is on of those the membership dictionary `d` (`id`) names, `first` when
    /// there is none or `d` is a group. The layer of one that is off can't show the content.
    fn first_on(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>, first: usize) -> usize {
        let on = |g: &usize| self.list.get(*g).is_some_and(|group| group.on);
        if on(&first) || !is_membership(d, id) {
            return first;
        }
        let groups = d.get::<Array<'_>>(b"OCGs");
        let mut groups = groups.iter().flat_map(|a| a.raw_iter()).filter_map(|i| i.as_obj_ref());
        groups.find_map(|id| self.index.get(&ObjectIdentifier::from(id)).copied().filter(on)).unwrap_or(first)
    }

    /// Reports the routed layer's visibility without recording new groups.
    /// A membership dictionary without a readable member inherits its enclosing route.
    fn routed_layer_visible(&self, d: &Dict<'_>, id: ObjectIdentifier, xref: &craft::pdf::syntax::xref::XRef) -> Option<bool> {
        let (id, d) = if d.get::<Name<'_>>(b"Type").is_some_and(|t| t.as_ref() == b"OCMD") {
            let first = d.get::<Array<'_>>(b"OCGs").and_then(|a| a.raw_iter().find_map(|i| i.as_obj_ref())).or_else(|| d.get_ref(b"OCGs"))?;
            let id = ObjectIdentifier::from(first);
            (id, xref.get::<Dict<'_>>(id)?)
        } else {
            (id, d.clone())
        };
        Some(match self.index.get(&id) {
            Some(i) => self.layer_visible(Some(*i)),
            // A new group would be noted as a top-level layer, on as `add` decides.
            None => self.full() || (usage(&d, b"View", b"ViewState") != Some(false) && !self.off.contains(&id)),
        })
    }

    /// The index of group `id` (dictionary `d`), noted if new (up to [`MAX_GROUPS`]).
    fn note(&mut self, id: ObjectIdentifier, d: &Dict<'_>) -> Option<usize> {
        match self.index.get(&id) {
            Some(i) => Some(*i),
            None => (!self.full()).then(|| self.add(id, d, false)),
        }
    }

    /// Whether the layer of `group` and those it is nested in are all visible.
    fn layer_visible(&self, group: Option<usize>) -> bool {
        self.every_layer(group, |layer| layer.on)
    }

    /// Whether the layer of `group` and those it is nested in are all visible and all print.
    fn layer_prints(&self, group: Option<usize>) -> bool {
        self.every_layer(group, |layer| layer.on && layer.print)
    }

    /// Whether `is` holds for the layer of `group` and each layer it is nested in.
    fn every_layer(&self, mut group: Option<usize>, is: impl Fn(&Ocg) -> bool) -> bool {
        for _ in 0..=MAX_NESTING {
            let Some(layer) = group.and_then(|index| self.list.get(index)) else { return true };
            if !is(layer) {
                return false;
            }
            group = layer.parent;
        }
        true
    }

    /// Whether art on the layer of `group` (`None`: a page's) shows and prints as `seen` says.
    fn layer_shows_as(&self, group: Option<usize>, seen: Seen) -> bool {
        self.layer_visible(group) == seen.shows && self.layer_prints(group) == seen.prints
    }
}

/// Is `d` a membership dictionary? `id`: its object, `None` for one in place.
fn is_membership(d: &Dict<'_>, id: Option<ObjectIdentifier>) -> bool {
    id.is_none() || d.get::<Name<'_>>(b"Type").as_deref() == Some(b"OCMD")
}

/// Read recommendations for the View event and View category. Keep the pinned interpreter's
/// bounds on applications, categories per application, and total group entries.
fn view_overrides(config: &Dict<'_>, xref: &craft::pdf::syntax::xref::XRef) -> HashMap<ObjectIdentifier, bool> {
    let mut overrides = HashMap::new();
    let Some(applications) = config.get::<Array<'_>>(b"AS") else { return overrides };
    let mut groups_left = 4096;
    for application in applications.raw_iter().take(256) {
        let application = match application {
            MaybeRef::Ref(reference) => xref.get::<Dict<'_>>(reference.into()),
            MaybeRef::NotRef(Object::Dict(dict)) => Some(dict),
            _ => None,
        };
        let Some(application) = application else { continue };
        if application.get::<Name<'_>>(b"Event").as_deref() != Some(b"View")
            || !application.get::<Array<'_>>(b"Category").is_some_and(|categories| {
                categories.raw_iter().take(16).any(|item| matches!(item, MaybeRef::NotRef(Object::Name(name)) if name.as_ref() == b"View"))
            })
        {
            continue;
        }
        let Some(groups) = application.get::<Array<'_>>(b"OCGs") else { continue };
        for item in groups.raw_iter().take(groups_left) {
            groups_left -= 1;
            let Some(id) = item.as_obj_ref().map(ObjectIdentifier::from) else { continue };
            if let Some(on) = xref.get::<Dict<'_>>(id).and_then(|group| usage(&group, b"View", b"ViewState")) {
                *overrides.entry(id).or_insert(true) &= on;
            }
        }
        if groups_left == 0 {
            break;
        }
    }
    overrides
}

/// The state (`ON` → true, `OFF` → false) group `d`'s usage `category` gives in `key`.
fn usage(d: &Dict<'_>, category: &[u8], key: &[u8]) -> Option<bool> {
    let state = d.get::<Dict<'_>>(b"Usage")?.get::<Dict<'_>>(category)?.get::<Name<'_>>(key)?;
    match state.as_ref() {
        b"ON" => Some(true),
        b"OFF" => Some(false),
        _ => None,
    }
}

/// A PDF text string: UTF-16 (with its byte order mark), UTF-8 (with one) or PDFDocEncoding
/// (ISO 32000-1 Annex D, Table D.2).
pub(crate) fn text_string(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    b.iter().map(|&c| pdf_doc_char(c)).collect()
}

/// Byte `c` of a PDFDocEncoding string. It matches Latin-1 except at 0x18 to 0x1F (accents) and
/// 0x80 to 0xA0 (punctuation, ligatures, letters and the euro sign); 0x9F has no character and
/// stays as it is.
fn pdf_doc_char(c: u8) -> char {
    const ACCENTS: [char; 8] = ['\u{2D8}', '\u{2C7}', '\u{2C6}', '\u{2D9}', '\u{2DD}', '\u{2DB}', '\u{2DA}', '\u{2DC}'];
    const HIGH: [char; 33] = [
        '\u{2022}', '\u{2020}', '\u{2021}', '\u{2026}', '\u{2014}', '\u{2013}', '\u{192}', '\u{2044}', '\u{2039}', '\u{203A}', '\u{2212}',
        '\u{2030}', '\u{201E}', '\u{201C}', '\u{201D}', '\u{2018}', '\u{2019}', '\u{201A}', '\u{2122}', '\u{FB01}', '\u{FB02}', '\u{141}', '\u{152}',
        '\u{160}', '\u{178}', '\u{17D}', '\u{131}', '\u{142}', '\u{153}', '\u{161}', '\u{17E}', '\u{9F}', '\u{20AC}',
    ];
    let mapped = match c {
        0x18..=0x1F => ACCENTS.get(usize::from(c - 0x18)),
        0x80..=0xA0 => HIGH.get(usize::from(c - 0x80)),
        _ => None,
    };
    mapped.copied().unwrap_or(char::from(c))
}

/// Calculate a 128-bit siphash of a value, matching hayro-interpret's `hash128`.
pub(crate) fn hash128<T: std::hash::Hash + ?Sized>(value: &T) -> u128 {
    let mut state = SipHasher13::new();
    value.hash(&mut state);
    state.finish128().as_u128()
}

/// An image's dictionary and object identity. Separate XObjects may have byte-identical
/// dictionaries while holding different samples. Inline samples are added by the caller.
pub(crate) fn image_key(st: &Stream<'_>) -> u128 {
    xobject_key(st.dict())
}

/// [`image_key`] of the form or image whose dictionary is `dict`.
pub(crate) fn xobject_key(dict: &Dict<'_>) -> u128 {
    let key = dict.cache_key();
    dict.obj_id().map_or(key, |id| hash128(&(key, id)))
}

/// Where the interpreter tells the device that art of an optional content group can begin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mark {
    /// A marked-content sequence ([`tag_key`]).
    Tag(u64),
    /// A form or image with a group of its own that is drawn ([`xobject_key`], cut to 64 bits). The
    /// interpreter doesn't tell the device of one that it can't read.
    XObject(u64),
}

impl Mark {
    /// The mark of the form or image whose dictionary is `dict`.
    pub fn xobject(dict: &Dict<'_>) -> Self {
        let key = xobject_key(dict);
        Self::XObject((key ^ (key >> 64)) as u64)
    }
}

/// Named mixed-ink images found in a pattern cell, and the shallowest scan depth.
pub(crate) struct PatternImages {
    depth: u32,
    pub images: HashSet<u128>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ImageScope {
    Pattern(u128),
    Type3(u128),
    Mask(ObjectIdentifier),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NestedImageRead {
    Type3Procedure(u128, u128),
    Mask(usize),
}

/// One image can recur in more than one form under the same outer scope.
#[derive(Default)]
struct ScopedImageSpaces {
    mixed: HashSet<u128>,
    other: HashSet<u128>,
}

#[derive(Clone)]
struct SelectedType3<'p> {
    font: Dict<'p>,
    select: Vec<u8>,
    resources: Resources<'p>,
}

#[derive(Clone)]
struct MaskReading<'p> {
    id: ObjectIdentifier,
    luminosity: bool,
    stream: Stream<'p>,
    resources: Resources<'p>,
}

#[derive(Clone)]
struct TilingPaint<'p> {
    stream: Rc<Stream<'p>>,
    depth: u32,
}

#[derive(Clone, Default)]
struct ImageState<'p> {
    font: Option<u128>,
    mask: Option<MaskSelection>,
    text_mode: i64,
    tiling: [Option<TilingPaint<'p>>; 2],
}

#[derive(Clone, Copy)]
enum MaskSelection {
    Tracked { index: usize, depth: u32 },
    Untracked,
}

#[derive(Default)]
struct NestedImageWarnings {
    mixed: HashSet<u128>,
    conflicting: HashSet<u128>,
}

impl NestedImageWarnings {
    fn record(&mut self, spaces: ScopedImageSpaces) {
        for key in spaces.mixed {
            if spaces.other.contains(&key) {
                self.conflicting.insert(key);
            } else {
                self.mixed.insert(key);
            }
        }
    }

    fn warning(&self, key: u128) -> Option<&'static str> {
        nested_image_note(self.mixed.contains(&key) || self.conflicting.contains(&key), self.conflicting.contains(&key))
    }
}

struct Type3ImageFont<'p> {
    /// Use the same font selection that the page or nested artwork uses.
    select: Vec<u8>,
    resources: Resources<'p>,
    encoding: HashMap<u8, Name<'p>>,
    procedures: HashMap<u128, NestedImageWarnings>,
    probe_codes: BTreeMap<u8, u128>,
}

/// One page as the interpreter walks it.
#[derive(Default)]
pub(crate) struct Scan<'p> {
    /// Each marked-content sequence, and each form and image drawn with a group of its own, in order:
    /// its mark and the layer (index into [`Ocgs::list`]) its art goes to. `None`: the layer of the
    /// art round it.
    pub tags: Vec<(Mark, Option<usize>)>,
    /// The groups of [`Self::tags`] on hidden layers, in a file read with them off: none of their
    /// art is drawn.
    pub undrawn: HashSet<usize>,
    /// The groups of [`Self::tags`] on hidden layers, whether their art is drawn or not.
    pub hidden: HashSet<usize>,
    /// The groups of [`Self::hidden`], and those on layers that don't print.
    pub withheld: HashSet<usize>,
    /// Those of [`Self::withheld`] that a form or image with a group of its own goes to. Art outside
    /// the groups beside it isn't put on them.
    pub withheld_xobjects: HashSet<usize>,
    /// Content was incomplete or a scan limit was reached. No document may be returned from
    /// this scan, since its routing no longer describes every object the interpreter draws.
    pub cut: bool,
    /// Each fill and each stroke of a path the interpreter draws (a fill-and-stroke operator is
    /// a fill, then a stroke; `sh` is a fill): whether it overprints.
    pub paints: Vec<bool>,
    /// The indices in [`Self::paints`] of the fills by `sh`, in order.
    pub shadings: Vec<usize>,
    /// The interpreter draws as many paths as the walk counts, so `shadings` tells which of them
    /// `sh` fills.
    pub shadings_placed: bool,
    /// How the text shown before each of [`Self::paints`] (since the one before it) overprints,
    /// and last the text after them all: one more entry than `paints`.
    pub texts: Vec<TextOverprint>,
    /// The see-through, blended and masked text before each of [`Self::paints`], counted as
    /// [`Self::texts`] is, in order. Told only where there is some. Empty when it isn't told for
    /// each path: [`Self::page_see_through_text`] then stands for all of it.
    see_through_text: Vec<SeeThroughRun>,
    /// The see-through, blended and masked text of the whole page, as if no path were painted
    /// between it.
    page_see_through_text: SeeThroughText,
    /// The paths of [`Self::paints`] the interpreter may not draw, in order.
    doubtful: Vec<Doubtful>,
    /// How many of those the interpreter doesn't draw ([`Self::match_see_through_text`]).
    missing: usize,
    /// Something on the page overprints (when nothing does, the overprint flags in `paints` and
    /// `texts` aren't read).
    pub overprints: bool,
    /// Something overprints with overprint mode 0, where a `DeviceCMYK` colour's zero components
    /// knock out; the document's overprint is the nonzero one (mode 1).
    pub zero_mode: bool,
    /// The images the page draws (image XObjects by object, inline images as `None`), each with
    /// whether it is drawn where a `/DefaultCMYK` is in scope, which replaces DeviceCMYK there
    /// (ISO 32000-2 §8.6.5.6). An image drawn both ways is `true`.
    pub cmyk_defaults: HashMap<Option<ObjectIdentifier>, bool>,
    /// Named image spaces resolved in their resource scopes, by stream key. A conflicting
    /// resolution is left to the interpreter rather than preserving inks from the wrong scope.
    pub image_spaces: HashMap<u128, Option<Object<'p>>>,
    /// Mixed images drawn by each tiling cell, resolved in the cell and form resource scopes.
    /// Diagnostic only: these readings never enter the page's paint or image caches.
    pub pattern_mixed_images: HashMap<u128, PatternImages>,
    // A mask group can be selected in several resource scopes. Classify only the selections
    // that reach a paint before combining warnings for the page's import report.
    mask_image_warnings: HashMap<ObjectIdentifier, NestedImageWarnings>,
    type3_image_spaces: HashMap<u128, Type3ImageFont<'p>>,
    /// Interpreter glyph key to font and glyph procedure.
    type3_image_glyphs: HashMap<u128, (u128, u128)>,
    /// A displayed Type 3 procedure supplied a mixed-ink diagnostic without a usable glyph key.
    pub(crate) unbound_type3_mixed_images: bool,
    /// An Indexed color space is incomplete, possibly preventing any image callback.
    pub incomplete_indexed_images: bool,
    /// Images require transfer-aware decoding on this page.
    pub has_transfer_images: bool,
    /// The colorant names of the Separation and DeviceN spaces the page sets (`cs`, `CS`), and of
    /// those of the shading patterns it sets (`scn`, `SCN`) and of the shadings it draws (`sh`),
    /// each once (none when the page uses more than [`MAX_INKS`] inks or changes ink more than
    /// [`MAX_INK_CHANGES`] times).
    pub inks: Vec<Vec<String>>,
    /// The inks each of [`Self::paints`] is painted in.
    paint_inks: Changes<Inks>,
    /// The inks of the text before each of [`Self::paints`], counted as [`Self::texts`] is: of its
    /// fills and of its strokes (indices into [`Self::inks`]), where all of its text shown in an
    /// ink is shown in the same one.
    text_inks: Changes<[Option<u32>; 2]>,
    /// Type 3 glyph cache key -> (font cache key, whether font has /ToUnicode).
    pub type3_cache_map: HashMap<u128, (u128, bool)>,
}

impl Scan<'_> {
    pub(crate) fn nested_image_warning(&self, scope: Option<ImageScope>, key: u128) -> Option<&'static str> {
        match scope? {
            ImageScope::Pattern(pattern) => self.pattern_mixed_images.get(&pattern)?.images.contains(&key).then_some(MIXED_NESTED_IMAGE),
            ImageScope::Mask(mask) => self.mask_image_warnings.get(&mask)?.warning(key),
            ImageScope::Type3(glyph) => {
                let (font, procedure) = self.type3_image_glyphs.get(&glyph)?;
                self.type3_image_spaces.get(font)?.procedures.get(procedure)?.warning(key)
            }
        }
    }
}

impl<'p> Scan<'p> {
    #[cfg(test)]
    pub(crate) fn bound_type3_glyph_count(&self) -> usize {
        self.type3_image_glyphs.len()
    }

    /// Type 3 glyph IDs are assigned by the interpreter as names are encountered. Ask the
    /// same font cache for keys of procedures that supplied diagnostics. One displayed code
    /// per procedure suffices, since codes for the same procedure share a glyph ID.
    pub(crate) fn bind_type3_image_glyphs(
        &mut self,
        xref: &'p craft::pdf::syntax::xref::XRef,
        cache: &InterpreterCache<'p>,
        settings: &InterpreterSettings,
    ) {
        if self.type3_image_spaces.is_empty() {
            return;
        }
        let settings =
            InterpreterSettings { warning_sink: std::sync::Arc::new(|_| {}), extended_warning_sink: std::sync::Arc::new(|_| {}), ..settings.clone() };
        let mut ctx = Context::new(Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), cache, xref, settings);
        for (&font, reading) in &self.type3_image_spaces {
            let mut bound = 0;
            if !reading.probe_codes.is_empty()
                && !reading.select.is_empty()
                && let Some(keys) = probe_glyph_keys(&reading.select, reading.probe_codes.keys().copied(), &reading.resources, &mut ctx)
            {
                for (&procedure, key) in reading.probe_codes.values().zip(keys) {
                    if let Some(key) = key {
                        self.type3_image_glyphs.insert(key, (font, procedure));
                        bound += 1;
                    }
                }
            }
            self.unbound_type3_mixed_images |= bound < reading.procedures.len();
        }
    }
}

/// Ask the interpreter for its own base encoding. In a synthetic font, assign
/// procedure names to half the codes with Differences and compare their glyph
/// keys to the untouched half. Swap the halves to cover all 256 base codes.
fn base_procedures<'p>(base: &Name<'_>, names: &[Name<'p>], xref: &craft::pdf::syntax::xref::XRef, parent: &Resources<'_>) -> HashMap<u8, Name<'p>> {
    use std::io::Write as _;

    const HALF: usize = 128;
    let mut encoding = HashMap::new();
    for (assigned, untouched) in [(0..=127, 128..=255), (128..=255, 0..=127)] {
        let start = assigned.start();
        for names in names.chunks(HALF) {
            let mut dict = b"<< /Font << /Probe << /Subtype /Type3 /FirstChar 0 /LastChar 0 /Widths [1000] /Encoding << /BaseEncoding /".to_vec();
            dict.extend_from_slice(base.as_ref());
            if write!(dict, " /Differences [{start}").is_err() {
                continue;
            }
            for name in names {
                dict.extend_from_slice(b" /");
                escape_name(&mut dict, name.as_ref());
            }
            dict.extend_from_slice(b"] >> >> >> >>");
            let Some(dict) = Dict::from_bytes(&dict) else { continue };
            let resources = Resources::from_scope(Some(dict), parent.clone());
            let cache = InterpreterCache::new();
            let mut ctx = Context::new(Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), &cache, xref, InterpreterSettings::default());
            let assigned = assigned.clone().take(names.len());
            let Some(keys) = probe_glyph_keys(b"BT /Probe 1 Tf", assigned.chain(untouched.clone()), &resources, &mut ctx) else { continue };
            let (assigned, keys) = keys.split_at(names.len());
            let names_by_key: HashMap<_, _> = assigned.iter().zip(names).filter_map(|(&key, name)| Some((key?, name))).collect();
            for (code, key) in untouched.clone().zip(keys) {
                if let Some(&name) = key.and_then(|key| names_by_key.get(&key)) {
                    encoding.insert(code, name.clone());
                }
            }
        }
    }
    encoding
}

fn probe_glyph_keys<'p>(
    select: &[u8],
    codes: impl Iterator<Item = u8>,
    resources: &Resources<'p>,
    ctx: &mut Context<'p>,
) -> Option<Vec<Option<u128>>> {
    use std::io::Write as _;

    let mut content = select.to_vec();
    content.extend_from_slice(b" <");
    let mut count = 0;
    for code in codes {
        write!(content, "{code:02X}").ok()?;
        count += 1;
    }
    content.extend_from_slice(b"> Tj ET");
    let mut probe = GlyphKeys(Vec::with_capacity(count));
    craft::pdf::interpret::interpret(TypedIter::new(&content), resources, ctx, &mut probe);
    (probe.0.len() == count).then_some(probe.0)
}

struct GlyphKeys(Vec<Option<u128>>);

impl<'p> Device<'p> for GlyphKeys {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'p>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'p>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'p>>, _: BlendMode) {}
    fn draw_glyph(&mut self, glyph: &Glyph<'p>, _: Affine, _: Affine, _: &Paint<'p>, _: &GlyphDrawMode) {
        self.0.push(match glyph {
            Glyph::Type3(glyph) => Some(glyph.cache_key()),
            Glyph::Outline(_) => None,
        });
    }
    fn draw_image(&mut self, _: Image<'p, '_>, _: Affine) {}
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

const MIXED_NESTED_IMAGE: &str = "mixed DeviceN images with unsupported graphics state use their alternate appearance";

fn nested_image_note(mixed: bool, other: bool) -> Option<&'static str> {
    match (mixed, other) {
        (true, true) => Some("an image has conflicting nested resource color spaces; its inks could not be preserved"),
        (true, false) => Some(MIXED_NESTED_IMAGE),
        (false, _) => None,
    }
}

impl Scan<'_> {
    /// The see-through, blended or masked text before the `k`-th path the interpreter draws
    /// ([`Self::match_see_through_text`]). When it can be the text before several of the walk's
    /// paths, what holds for each of them, or for all of the page's when they are more than
    /// [`MAX_RUNS_COMPARED`].
    pub fn see_through_text(&self, k: usize) -> SeeThroughText {
        // The path it is before is the walk's `k`-th and as many more as the interpreter left out
        // before it: at most `missing`, and at least those no path after it can make up for. So the
        // walk is sure of at most `k` paths before it, and of at least `k` less those in doubt that
        // are drawn.
        let drawn = self.doubted().saturating_sub(self.missing);
        let from = self.see_through_text.partition_point(|r| r.before < k || self.certain_before(r.before) < k.saturating_sub(drawn));
        let to = self.see_through_text.partition_point(|r| r.before <= k.saturating_add(self.missing) && self.certain_before(r.before) <= k);
        let runs = self.see_through_text.get(from..to).unwrap_or_default();
        if self.see_through_text.is_empty() || runs.len() > MAX_RUNS_COMPARED {
            return self.page_see_through_text;
        }
        // Text with only paths in doubt between may all be shown before the same path; text on both
        // sides of any other path isn't.
        let mut told: Option<SeeThroughText> = None;
        let mut together: Option<(SeeThroughText, usize, usize)> = None;
        for r in runs {
            let certain = self.certain_before(r.before);
            let text = match together {
                Some((text, object, at)) if at == certain => text.and(r.text, object == r.object),
                Some((text, ..)) => {
                    told = Some(told.map_or(text, |t| t.or(text)));
                    r.text
                }
                None => r.text,
            };
            together = Some((text, r.object, certain));
        }
        match (told, together) {
            (Some(told), Some((text, ..))) => told.or(text),
            (_, Some((text, ..))) => text,
            _ => SeeThroughText::default(),
        }
    }

    /// The interpreter may not draw the `k`-th path ([`Self::doubtful`]), one after those before.
    fn doubt(&mut self, k: usize) {
        let before = self.doubted();
        let full = self.doubtful.len() >= max_see_through_runs();
        match self.doubtful.last_mut() {
            // With no room for more, the paths between are in doubt as well.
            Some(d) if full || k <= d.last.saturating_add(1) => d.last = k,
            _ => self.doubtful.push(Doubtful { first: k, last: k, before }),
        }
    }

    /// How many paths the interpreter may not draw.
    fn doubted(&self) -> usize {
        self.doubtful.last().map_or(0, |d| d.before + d.count())
    }

    /// How many of the paths before the walk's `k`-th the interpreter draws for certain.
    fn certain_before(&self, k: usize) -> usize {
        let n = self.doubtful.partition_point(|d| d.first < k);
        let doubted = n.checked_sub(1).and_then(|i| self.doubtful.get(i)).map_or(0, |d| d.before + d.count().min(k - d.first));
        k.saturating_sub(doubted)
    }

    /// Does [`Self::see_through_text`] depend on which path the text is before?
    pub fn see_through_text_varies(&self) -> bool {
        self.see_through_text.iter().any(|r| r.text != self.page_see_through_text)
    }

    /// The interpreter draws `drawn` paths on the page (`None`: that isn't known). When it leaves
    /// out some of the walk's, they are among those in doubt ([`Self::doubtful`]), and
    /// [`Self::see_through_text`] is told from that. When these don't account for the count, all of
    /// the page's text is told as one.
    pub fn match_see_through_text(&mut self, drawn: Option<usize>) {
        let missing = drawn.and_then(|n| self.paints.len().checked_sub(n));
        if missing == Some(0) {
            return;
        }
        let Some(missing) = missing.filter(|n| *n <= self.doubted()) else {
            self.see_through_text = Vec::new();
            return;
        };
        self.missing = missing;
        // Text before a path in doubt or right after it may be shown with opaque text of another
        // text object, filled or not, on the other side of that path.
        for d in &self.doubtful {
            let last = d.last.saturating_add(1);
            let shown = self.texts.get(d.first..=last).unwrap_or_default().iter().filter(|t| **t != TextOverprint::None).count();
            if shown > 1 {
                let from = self.see_through_text.partition_point(|r| r.before < d.first);
                let near = self.see_through_text.iter_mut().skip(from).take_while(|r| r.before <= last);
                near.for_each(|r| (r.text.with_opaque, r.text.filled) = (false, true));
            }
        }
    }

    /// The colorant names of the ink the walk found `at` painted in: a path's, or the fills' (the
    /// `stroke`s') of the text before a path. `pattern`: the interpreter paints with a pattern,
    /// whose shading's ink it is (text painted with one isn't followed); else the color space's.
    pub fn ink(&self, at: Walked, stroke: bool, pattern: bool) -> Option<&[String]> {
        let i = match at {
            Walked::Path(k) => {
                let inks = self.paint_inks.at(k);
                if pattern { inks.pattern } else { inks.space }
            }
            Walked::Text(_) if pattern => None,
            Walked::Text(k) => self.text_inks.at(k)[usize::from(stroke)],
        }?;
        self.inks.get(usize::try_from(i).ok()?).map(Vec::as_slice)
    }
}

/// The inks a fill or a stroke paints in (indices into [`Scan::inks`]): that of the color space
/// set last (`cs`, `CS`), and that of the shading of the pattern named last (`scn`, `SCN`). The
/// interpreter's paint, a color or a pattern, says which of the two it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Inks {
    space: Option<u32>,
    pattern: Option<u32>,
}

/// What the interpreter draws, counted as the walk counts it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Walked {
    /// The `k`-th path ([`Scan::paints`]).
    Path(usize),
    /// The text shown before the `k`-th path ([`Scan::texts`]).
    Text(usize),
}

/// A value for each index from 0, kept as the indices where it changes (the default before the
/// first).
#[derive(Default)]
struct Changes<T>(Vec<(usize, T)>);

impl<T: Copy + Default + PartialEq> Changes<T> {
    /// The value is `v` from index `at` on (`at` past the indices set before). `false`: the value
    /// changes there and [`MAX_INK_CHANGES`] changes are kept already, so this one isn't kept.
    fn set(&mut self, at: usize, v: T) -> bool {
        if self.0.last().map_or(T::default(), |(_, last)| *last) == v {
            return true;
        }
        if self.0.len() >= MAX_INK_CHANGES {
            return false;
        }
        self.0.push((at, v));
        true
    }

    /// The value at index `k`.
    fn at(&self, k: usize) -> T {
        let n = self.0.partition_point(|(at, _)| *at <= k);
        n.checked_sub(1).and_then(|i| self.0.get(i)).map_or(T::default(), |(_, v)| *v)
    }
}

/// The ink of the text shown between two painted paths: of its fills, or of its strokes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum RunInk {
    /// No text is shown in an ink.
    #[default]
    None,
    /// All of the text shown in an ink is shown in this one.
    One(u32),
    /// Text is shown in several inks, which can't be told apart by glyph.
    Several,
}

impl RunInk {
    /// With more text shown in `ink` (`None`: in no ink).
    fn and(self, ink: Option<u32>) -> Self {
        match (self, ink) {
            (_, None) => self,
            (Self::None, Some(i)) => Self::One(i),
            (Self::One(j), Some(i)) if i == j => self,
            _ => Self::Several,
        }
    }

    fn ink(self) -> Option<u32> {
        match self {
            Self::One(i) => Some(i),
            _ => None,
        }
    }
}

/// How the text shown between two painted paths overprints.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum TextOverprint {
    /// No text is shown there.
    #[default]
    None,
    /// All of it is shown with these parameters.
    All { fill: bool, stroke: bool },
    /// Text is shown with different parameters, which can't be told apart by glyph.
    Mixed,
}

/// The text knockout (`TK` in an `ExtGState`) of the text shown between two painted paths.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum TextKnockout {
    /// The glyphs of a text object replace each other where they overlap.
    #[default]
    On,
    /// They composite one by one.
    Off,
    /// Some of the text has it on and some off, which can't be told apart by glyph.
    Mixed,
}

/// The text shown between two painted paths that shows what is below it (see-through, blended or
/// masked).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SeeThroughText {
    pub knockout: TextKnockout,
    /// All of it is of one text object (`BT` to `ET`).
    pub one_object: bool,
    /// So is the opaque text shown with it.
    pub with_opaque: bool,
    /// Some of it is both filled and stroked (`Tr` 2 or 6).
    pub fill_stroke: bool,
    /// Some of it is stroked and not filled (`Tr` 1 or 5).
    pub stroke_only: bool,
    /// Filled text, opaque or not, is shown with it, or it is filled itself.
    filled: bool,
}

impl SeeThroughText {
    /// This text and that shown after it, `next`, which is of the text object of the last of this
    /// (`same_object`) or not.
    fn and(self, next: Self, same_object: bool) -> Self {
        Self {
            knockout: if self.knockout == next.knockout { next.knockout } else { TextKnockout::Mixed },
            one_object: self.one_object && next.one_object && same_object,
            with_opaque: self.with_opaque && next.with_opaque,
            fill_stroke: self.fill_stroke || next.fill_stroke,
            stroke_only: self.stroke_only || next.stroke_only,
            filled: self.filled || next.filled,
        }
    }

    /// What holds whichever of this text and `other` is shown. Text that is only stroked, with no
    /// filled text before the same path that its strokes could be taken for the strokes of, leaves
    /// the other as it is.
    fn or(self, other: Self) -> Self {
        let mixed = |t: Self| t.stroke_only && t.filled;
        Self {
            knockout: if self.knockout == other.knockout { other.knockout } else { TextKnockout::Mixed },
            one_object: self.one_object && other.one_object,
            with_opaque: self.with_opaque && other.with_opaque,
            fill_stroke: self.fill_stroke || other.fill_stroke,
            stroke_only: mixed(self) || mixed(other) || (self.stroke_only && other.stroke_only),
            filled: self.filled || other.filled,
        }
    }
}

/// The see-through, blended or masked text shown between two painted paths.
struct SeeThroughRun {
    /// The index in [`Scan::paints`] of the path after it.
    before: usize,
    text: SeeThroughText,
    /// The text object of the last of it.
    object: usize,
}

/// Painted paths, one after another, that the interpreter may not draw: those of a form that it may
/// skip ([`Walker::draws_forms`]), the fills of shadings, which it may not be able to read, and
/// those drawn where it may not have kept the graphics state.
struct Doubtful {
    /// The indices in [`Scan::paints`] of the first and of the last of them.
    first: usize,
    last: usize,
    /// How many paths in doubt are before them.
    before: usize,
}

impl Doubtful {
    fn count(&self) -> usize {
        self.last - self.first + 1
    }
}

/// This tracks overprint parameters (ISO 32000-1 §8.6.7; `OP`, `op` and `OPM` in Table 58),
/// fill and stroke inks, and transfer functions for images.
#[derive(Clone, Default)]
struct State<'p> {
    stroke: bool,
    fill: bool,
    /// Overprint mode 1 (nonzero overprint).
    nonzero: bool,
    /// `TK`: on or off.
    text_knockout: TextKnockout,
    /// Fills, and strokes, are see-through (`ca` and `CA` below 1).
    see_through: [bool; 2],
    /// A blend mode other than Normal is set.
    blended: bool,
    /// Lines have round caps (`J` or `LC` 1).
    round_caps: bool,
    /// The inks of fills and of strokes.
    inks: [Inks; 2],
    transfer: bool,
    variable_storage: bool,
    /// How many of [`Walker::frames`] are open in this state: restoring the state before it
    /// closes the clips set since.
    frames: usize,
    /// The current transformation matrix.
    ctm: Affine,
    /// A box in the page's user space that holds all the clips set leave of it (`None`: no clip is
    /// set).
    clip: Option<Rect>,
    /// The clips may leave less than that box.
    clip_rough: bool,
    images: ImageState<'p>,
}

/// Does the blend mode that the graphics state `d` sets blend: `BM`, a name or an array of them whose
/// first known one counts? As in the interpreter, one it doesn't know is Normal.
fn blends(d: &Dict<'_>) -> bool {
    let known = |name: &Name<'_>| {
        let blend: [&[u8]; 15] = [
            b"Multiply",
            b"Screen",
            b"Overlay",
            b"Darken",
            b"Lighten",
            b"ColorDodge",
            b"ColorBurn",
            b"HardLight",
            b"SoftLight",
            b"Difference",
            b"Exclusion",
            b"Hue",
            b"Saturation",
            b"Color",
            b"Luminosity",
        ];
        if name.as_ref() == b"Normal" { Some(false) } else { blend.contains(&name.as_ref()).then_some(true) }
    };
    match d.get::<Name<'_>>(b"BM") {
        Some(name) => known(&name),
        None => d.get::<Array<'_>>(b"BM").and_then(|names| names.iter::<Name<'_>>().find_map(|name| known(&name))),
    }
    .unwrap_or(false)
}

impl State<'_> {
    /// Does text shown now fill, and does it stroke, whether or not it clips too? As in the
    /// interpreter, a text rendering mode it doesn't know fills.
    fn text_paints(&self) -> (bool, bool) {
        match self.images.text_mode {
            3 | 7 => (false, false),
            1 | 5 => (false, true),
            2 | 6 => (true, true),
            _ => (true, false),
        }
    }

    /// Does text shown now paint so that what is below it shows: see-through, blended or masked?
    fn text_composites(&self) -> bool {
        let (fills, strokes) = self.text_paints();
        let [fill, stroke] = self.see_through;
        (fills || strokes) && (self.blended || self.images.mask.is_some() || (fills && fill) || (strokes && stroke))
    }
}

/// Which layer a frame's group can go to, as the reopen check follows the builder's first claim.
#[derive(Clone, Copy, Default)]
struct Claim {
    /// The layer may be visible.
    on: bool,
    /// The layer may be hidden.
    off: bool,
    /// The first claim is known, and later claims change nothing.
    settled: bool,
}

impl Claim {
    /// A claim for one layer, visible (`layer_on`) or not.
    fn for_layer(layer_on: bool) -> Self {
        Self { on: layer_on, off: !layer_on, settled: true }
    }

    /// Add `claim` while this one is not settled.
    fn merge(&mut self, claim: Self) {
        if !self.settled {
            self.on |= claim.on;
            self.off |= claim.off;
            self.settled = claim.settled;
        }
    }
}

/// A clip or form open in the walk, whose art the builder gathers.
#[derive(Default)]
struct ReopenFrame {
    /// The first tag or art can settle the group layer's visibility.
    claim: Claim,
    /// The first art supplies the layer visibility if the builder skips the group.
    first_art: Claim,
    /// An all-on copy draws art in it.
    art: bool,
    /// Some of that art is hidden in the file.
    hidden_art: bool,
    /// Some of that art is visible in the file and is drawn on a visible layer.
    shown_art: bool,
    /// The form is a transparency group, which the builder can keep as one group on one layer. The
    /// art of a clip, and of any other form, goes to its own layers.
    one_group: bool,
}

/// The path being built, as far as it tells what the interpreter draws of it.
#[derive(Default)]
struct BuiltPath {
    /// `re` or `m` began a path ([`path_paint`]).
    begun: bool,
    /// Where the last subpath starts, in user space. `None`: the path is empty.
    start: Option<kurbo::Point>,
    /// The last subpath has a segment, or is closed.
    built: bool,
    /// The last subpath has a point other than its start.
    leaves: bool,
    /// The last subpath is closed: a segment after it begins another one at the same start.
    closed: bool,
    /// A subpath before the last is drawn by a stroke whatever its caps.
    drawn: bool,
    extent: Extent,
    /// The extent of the path that ended last.
    ended: Extent,
}

/// What a path covers, in user space.
#[derive(Clone, Copy, Default)]
struct Extent {
    /// Holds all the path's points, those of its curves' control points included (`None`: the path
    /// is empty).
    bounds: Option<Rect>,
    /// The path is one `re`, which covers all of `bounds`.
    rect: bool,
}

impl Extent {
    fn add(&mut self, point: kurbo::Point) {
        self.bounds = Some(self.bounds.map_or(Rect::from_points(point, point), |b| b.union_pt(point)));
        self.rect = false;
    }
}

impl BuiltPath {
    /// Follow `op`. `true`: it strokes the path and the interpreter draws that stroke, whose line
    /// caps are `round` or not. It draws none of an empty path, nor, unless the caps are round, of
    /// one whose subpaths, closed or with segments, all stay at a point (ISO 32000-1 §8.5.3.2).
    fn follow(&mut self, op: &TypedInstruction<'_, '_>, round: bool) -> bool {
        let point = |x: f64, y: f64| kurbo::Point::new(x, y);
        let strokes = match op {
            TypedInstruction::MoveTo(m) => {
                self.begin(point(m.0.as_f64(), m.1.as_f64()));
                return false;
            }
            TypedInstruction::RectPath(r) => {
                let (x, y) = (r.0.as_f64(), r.1.as_f64());
                let first = self.extent.bounds.is_none();
                self.begin(point(x, y));
                self.segment([point(x + r.2.as_f64(), y + r.3.as_f64())]);
                self.close();
                self.extent.rect = first;
                return false;
            }
            TypedInstruction::LineTo(l) => {
                self.segment([point(l.0.as_f64(), l.1.as_f64())]);
                return false;
            }
            TypedInstruction::CubicTo(c) => {
                self.segment([point(c.0.as_f64(), c.1.as_f64()), point(c.2.as_f64(), c.3.as_f64()), point(c.4.as_f64(), c.5.as_f64())]);
                return false;
            }
            TypedInstruction::CubicStartTo(c) => {
                self.segment([point(c.0.as_f64(), c.1.as_f64()), point(c.2.as_f64(), c.3.as_f64())]);
                return false;
            }
            TypedInstruction::CubicEndTo(c) => {
                self.segment([point(c.0.as_f64(), c.1.as_f64()), point(c.2.as_f64(), c.3.as_f64())]);
                return false;
            }
            TypedInstruction::ClosePath(_) => {
                self.close();
                return false;
            }
            TypedInstruction::CloseAndStrokePath(_)
            | TypedInstruction::CloseFillAndStrokeEvenOdd(_)
            | TypedInstruction::CloseFillAndStrokeNonZero(_) => {
                self.close();
                true
            }
            TypedInstruction::StrokePath(_) | TypedInstruction::FillAndStrokeEvenOdd(_) | TypedInstruction::FillAndStrokeNonZero(_) => true,
            TypedInstruction::EndPath(_)
            | TypedInstruction::FillPathEvenOdd(_)
            | TypedInstruction::FillPathNonZero(_)
            | TypedInstruction::FillPathNonZeroCompatibility(_) => false,
            _ => return false,
        };
        // The path ends here. `begun` is [`path_paint`]'s to end.
        let path = std::mem::replace(self, Self { begun: self.begun, ended: self.extent, ..Self::default() });
        strokes && path.start.is_some() && (round || path.drawn || path.last_drawn())
    }

    /// Does a stroke draw the last subpath whatever its caps? One of a start alone is still handed
    /// to the device.
    fn last_drawn(&self) -> bool {
        self.start.is_some() && (self.leaves || !self.built)
    }

    fn begin(&mut self, start: kurbo::Point) {
        self.drawn |= self.last_drawn();
        (self.start, self.built, self.leaves, self.closed) = (Some(start), false, false, false);
        self.extent.add(start);
    }

    /// A segment through `points`. The interpreter leaves out one with no point before it.
    fn segment<const N: usize>(&mut self, points: [kurbo::Point; N]) {
        let Some(start) = self.start else { return };
        if self.closed {
            self.begin(start);
        }
        self.built = true;
        self.leaves |= points.iter().any(|p| *p != start);
        points.into_iter().for_each(|p| self.extent.add(p));
    }

    fn close(&mut self) {
        if self.start.is_some() {
            (self.built, self.closed) = (true, true);
        }
    }
}

/// Tracks whether an open text object has shown glyphs in a clipping mode.
#[derive(Default)]
struct TextClip {
    /// `None`: no text object is open.
    pending: Option<bool>,
    /// The interpreter shows glyphs of this text object in a clipping mode. The clip applies to the
    /// graphics state the object ends in, which may not be the one the mode was set in.
    shown: bool,
}

impl TextClip {
    fn begin(&mut self) {
        self.pending = Some(false);
    }

    fn show(&mut self, mode: i64) {
        if (4..=7).contains(&mode)
            && let Some(pending) = &mut self.pending
        {
            *pending = true;
        }
    }

    fn end(&mut self) -> bool {
        self.pending.take().unwrap_or_default()
    }
}

/// A form's `/Matrix` (`dict`), the identity when it has none or it can't be read.
fn form_matrix(dict: &Dict<'_>) -> Affine {
    dict.get::<[f64; 6]>(b"Matrix").filter(|m| m.iter().all(|v| v.is_finite())).map_or(Affine::IDENTITY, Affine::new)
}

/// The matrix a `cm` operator concatenates.
fn cm_matrix(t: &craft::pdf::syntax::content::ops::Transform) -> Affine {
    Affine::new([t.0.as_f64(), t.1.as_f64(), t.2.as_f64(), t.3.as_f64(), t.4.as_f64(), t.5.as_f64()])
}

/// A marked-content tag as [`Scan::tags`] keeps it: its FNV-1a hash (the tags are only compared,
/// and a page can have millions).
pub(crate) fn tag_key(tag: &[u8]) -> u64 {
    tag.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// [`MAX_OPS`], lowered by tests that need a page past it.
#[cfg(not(test))]
fn max_ops() -> usize {
    MAX_OPS
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_OPS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_OPS) };
}

#[cfg(test)]
fn max_ops() -> usize {
    TEST_MAX_OPS.with(std::cell::Cell::get)
}

/// [`MAX_SEE_THROUGH_RUNS`], lowered by tests that need a page past it.
#[cfg(not(test))]
fn max_see_through_runs() -> usize {
    MAX_SEE_THROUGH_RUNS
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_SEE_THROUGH_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_SEE_THROUGH_RUNS) };
}

#[cfg(test)]
fn max_see_through_runs() -> usize {
    TEST_MAX_SEE_THROUGH_RUNS.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_NESTED_CONTENT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_FORM_CONTENT) };
}

#[cfg(not(test))]
fn max_window() -> usize {
    MAX_WINDOW
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_WINDOW: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WINDOW) };
}

#[cfg(test)]
fn max_window() -> usize {
    TEST_MAX_WINDOW.with(std::cell::Cell::get)
}

pub(crate) fn incomplete_content() -> PdfError {
    PdfError::Parse("PDF content is incomplete or exceeds the reader's limits; no document was imported".into())
}

/// Whitespace and comments after the final instruction do not make an incomplete tail.
fn blank_tail(mut bytes: &[u8]) -> bool {
    loop {
        let first = bytes.iter().position(|b| !matches!(b, 0 | 9 | 10 | 12 | 13 | 32)).unwrap_or(bytes.len());
        bytes = bytes.get(first..).unwrap_or_default();
        if bytes.first() == Some(&b'%') {
            let end = bytes.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(bytes.len());
            bytes = bytes.get(end..).unwrap_or_default();
        } else {
            return bytes.is_empty();
        }
    }
}

fn resource_key(res: &Resources<'_>) -> u128 {
    hash128(&(
        res.color_spaces.cache_key(),
        res.x_objects.cache_key(),
        res.fonts.cache_key(),
        res.patterns.cache_key(),
        res.ext_g_states.cache_key(),
        res.properties.cache_key(),
        res.parent().map(resource_key),
    ))
}

/// Whether a text-showing operator shows any glyphs: an empty string or a `TJ` array of
/// adjustments alone shows none.
fn shows_glyphs(op: &TypedInstruction<'_, '_>) -> bool {
    match op {
        TypedInstruction::ShowText(text) => !text.0.as_bytes().is_empty(),
        TypedInstruction::NextLineAndShowText(text) => !text.0.as_bytes().is_empty(),
        TypedInstruction::ShowTextWithParameters(text) => !text.2.as_bytes().is_empty(),
        TypedInstruction::ShowTexts(text) => {
            text.0.iter::<Object<'_>>().any(|item| matches!(item, Object::String(text) if !text.as_bytes().is_empty()))
        }
        _ => false,
    }
}

/// Returns the painted sides when an operator ends the path. Both sides are false for an empty or unpainted path.
fn path_paint(op: &TypedInstruction<'_, '_>, has_path: &mut bool) -> Option<[bool; 2]> {
    let sides = match op {
        TypedInstruction::RectPath(_) | TypedInstruction::MoveTo(_) => {
            *has_path = true;
            return None;
        }
        TypedInstruction::EndPath(_) => [false; 2],
        TypedInstruction::FillPathEvenOdd(_) | TypedInstruction::FillPathNonZero(_) | TypedInstruction::FillPathNonZeroCompatibility(_) => {
            [true, false]
        }
        TypedInstruction::StrokePath(_) | TypedInstruction::CloseAndStrokePath(_) => [false, true],
        TypedInstruction::FillAndStrokeEvenOdd(_)
        | TypedInstruction::FillAndStrokeNonZero(_)
        | TypedInstruction::CloseFillAndStrokeEvenOdd(_)
        | TypedInstruction::CloseFillAndStrokeNonZero(_) => [true, true],
        _ => return None,
    };
    Some(if std::mem::take(has_path) { sides } else { [false; 2] })
}

pub(crate) struct Walker<'w, 'p> {
    ocgs: &'w mut Ocgs,
    /// The groups that are off for the interpreter (none once [`all_on`] turned them on).
    off: HashSet<ObjectIdentifier>,
    all_on: bool,
    xref: &'p craft::pdf::syntax::xref::XRef,
    pub(crate) fonts: &'w mut FontNames,
    /// The font dictionaries ([`Dict::cache_key`]) whose fonts were noted: a form drawn again with
    /// the same resources isn't read for its fonts again.
    pub(crate) font_dicts: HashSet<u128>,
    visible: Vec<bool>,
    /// For each level of [`Self::visible`]: whether an all-on copy draws its content, and whether
    /// the layer the builder routes that content to is visible (`None`: content no tag routes).
    reopen: Vec<(bool, Option<bool>)>,
    /// How a viewer treats the content of each level of [`Self::visible`]. Told only where that
    /// can differ from how the groups' layers do ([`Ocgs::withholds`]).
    seen: Vec<Seen>,
    /// The layer the art of each level of [`Self::visible`] goes to (`None`: the page's).
    layers: Vec<Option<usize>>,
    /// The operators and form bytes read in forms drawn inside hidden content, which only the
    /// reopen check reads ([`Self::reopen_hidden_form`]).
    hidden_ops: usize,
    hidden_content: usize,
    /// The walk decides whether an all-on copy keeps the file's visibility
    /// ([`reopen_changes_visibility`]).
    check_reopen: bool,
    /// The clips and forms open, innermost last ([`Self::open_frame`]).
    frames: Vec<ReopenFrame>,
    ops: usize,
    max_ops: usize,
    max_form_bytes: usize,
    /// The bytes of form content walked so far ([`MAX_FORM_CONTENT`]).
    form_content: usize,
    /// Separate budgets keep nested-image diagnostics out of the page alignment walk.
    max_nested_content: usize,
    nested_content: usize,
    nested_ops: usize,
    nested_image_notes: usize,
    /// Deduplicate nested readings in a resource scope, including recursive masks and fonts.
    nested_image_reads: HashMap<(NestedImageRead, u128), u32>,
    selected_fonts: HashMap<u128, SelectedType3<'p>>,
    type3_base_names: usize,
    mask_indices: HashMap<(ObjectIdentifier, bool, u128), usize>,
    masks: Vec<MaskReading<'p>>,
    out: Scan<'p>,
    /// Artwork whose visibility cannot be preserved when reopening without the catalog groups.
    reopen_unsafe: bool,
    /// The saved graphics states' overprint parameters and inks, the current one last, pushed and
    /// popped as the interpreter does its states.
    states: Vec<State<'p>>,
    /// The `q`s past [`MAX_STATES`] whose `Q` has not come.
    unkept: usize,
    /// A matrix was concatenated after the interpreter may have skipped a save.
    ctm_lost: bool,
    transfer_seen: bool,
    transfer_restore_uncertain: bool,
    /// The text shown since the last painted path.
    text: TextOverprint,
    /// The text since the last painted path that shows what is below it, and the text object
    /// ([`Self::text_object`]) of the last of it (`None`: there is none).
    see_through_text: Option<(SeeThroughText, usize)>,
    /// The text object of the last text painted since the last painted path, whether all of that
    /// text is of it, and whether some of it is filled (`None`: there is none).
    painted_text: Option<(usize, bool, bool)>,
    /// [`Self::see_through_text`] of all the page's text so far.
    page_see_through_text: Option<(SeeThroughText, usize)>,
    /// [`Self::painted_text`] of all the page's text so far.
    page_painted_text: Option<(usize, bool, bool)>,
    /// See-through text is shown before more than [`MAX_SEE_THROUGH_RUNS`] paths.
    see_through_text_cut: bool,
    /// How many of the visible forms being walked the interpreter may skip.
    doubted_forms: usize,
    /// How many visible forms began so far.
    forms: usize,
    /// The part of the page in each of its boxes, in user space: whichever one it is opened to, the
    /// interpreter draws there.
    page_core: Rect,
    /// How many text objects began or ended so far: the text shown while it stays the same is of
    /// one.
    text_object: usize,
    /// The path being built.
    path: BuiltPath,
    /// How many states were saved when the content stream walked now began ([`Self::saves`]).
    stream_floor: (usize, usize),
    /// The inks of the text shown since the last painted path: of its fills, of its strokes.
    text_inks: [RunInk; 2],
    /// The index in [`Scan::inks`] of each list of colorant names.
    ink_index: HashMap<Vec<String>, u32>,
    /// More inks or changes of ink than are kept: the page's inks are left out.
    inks_cut: bool,
}

fn marked_content_oc<'p>(property: &Object<'p>, res: &Resources<'p>) -> Option<(Dict<'p>, ObjectIdentifier)> {
    fn property_oc<'p>(dict: &Dict<'p>, key: &[u8]) -> Option<(Dict<'p>, ObjectIdentifier)> {
        Some((dict.get::<Dict<'_>>(key).unwrap_or_default(), dict.get_ref(key)?.into()))
    }
    match property {
        Object::Name(name) => property_oc(&res.properties, name.as_ref()),
        other => property_oc(dict_or_stream(other)?.0, b"OC"),
    }
}

fn is_pattern_space(name: &Name<'_>, res: &Resources<'_>) -> bool {
    match name.as_ref() {
        b"Pattern" => return true,
        b"DeviceRGB" | b"RGB" | b"DeviceGray" | b"G" | b"DeviceCMYK" | b"CMYK" | b"CalCMYK" => return false,
        _ => {}
    }
    let pattern = |name: &Name<'_>| name.as_ref() == b"Pattern";
    match res.get_color_space(name) {
        Some(Object::Name(name)) => pattern(&name),
        Some(Object::Array(space)) => {
            space.raw_iter().next().is_some_and(|entry| matches!(entry, MaybeRef::NotRef(Object::Name(name)) if pattern(&name)))
        }
        _ => false,
    }
}

impl<'p> Walker<'_, 'p> {
    fn is_visible(&self) -> bool {
        self.visible.last().copied().unwrap_or(true)
    }

    fn begin(&mut self, on: bool) {
        let v = self.is_visible() && on;
        self.visible.push(v);
        self.reopen.push(self.reopen_level());
        self.seen.push(self.seen.last().copied().unwrap_or(Seen { shows: true, prints: true }));
        self.layers.push(self.layers.last().copied().flatten());
    }

    fn end(&mut self) {
        self.end_past(self.visible.len().saturating_sub(1));
    }

    /// End the levels past the first `levels`.
    fn end_past(&mut self, levels: usize) {
        self.visible.truncate(levels);
        self.reopen.truncate(levels);
        self.seen.truncate(levels);
        self.layers.truncate(levels);
    }

    /// The current level is content marked with `dict` (`id`) → how a viewer treats it. A group whose
    /// layer comes in hidden counts as off, also where only its view state says so.
    fn see(&mut self, dict: &Dict<'_>, id: Option<ObjectIdentifier>) -> Option<Seen> {
        if !self.ocgs.withholds {
            return None;
        }
        let ocgs = &*self.ocgs;
        let state = |id: &ObjectIdentifier| ocgs.index.get(id).and_then(|&i| ocgs.list.get(i));
        let drawn = |id: &ObjectIdentifier| !ocgs.off.contains(id);
        let shown = |id: &ObjectIdentifier| drawn(id) && state(id).is_none_or(|g| g.on);
        let printed = |id: &ObjectIdentifier| shown(id) && state(id).is_none_or(|g| g.print);
        let shows = self.marked_on(dict, id, &drawn, true) && self.marked_on(dict, id, &shown, true);
        let prints = shows && self.marked_on(dict, id, &printed, true);
        let top = self.seen.last_mut()?;
        *top = Seen { shows: top.shows && shows, prints: top.prints && prints };
        Some(*top)
    }

    /// Whether an all-on copy draws the current content, and whether the layer a tag routes it to
    /// is visible (`None`: no tag routes it).
    fn reopen_level(&self) -> (bool, Option<bool>) {
        self.reopen.last().copied().unwrap_or((true, None))
    }

    /// The current level is content tagged with `dict` (`id`). In an all-on copy it is drawn
    /// when its enclosing content is and the tag is on, on the layer `layer_on` says is visible
    /// (`None`: the enclosing content's layer).
    fn reopen_route(&mut self, dict: &Dict<'_>, id: Option<ObjectIdentifier>, layer_on: Option<bool>) {
        let drawn = self.content_visible(dict, id, true);
        if let Some(top) = self.reopen.last_mut() {
            top.0 &= drawn;
            top.1 = layer_on.or(top.1);
        }
    }

    /// Record art that an all-on copy draws. Hidden art on a visible layer blocks reopening.
    /// Art a tag routes settles any unsettled layer claims in the current frame; the builder
    /// lets other art claim nothing.
    fn reopen_drawn(&mut self) {
        let (drawn, route) = self.reopen_level();
        if !self.check_reopen || !drawn {
            return;
        }
        let hidden = !self.is_visible();
        let layer_on = route.unwrap_or(true);
        self.reopen_unsafe |= hidden && layer_on;
        if let Some(frame) = self.frames.last_mut() {
            if let Some(route) = route {
                let claim = Claim::for_layer(route);
                frame.claim.merge(claim);
                frame.first_art.merge(claim);
            }
            frame.art = true;
            frame.hidden_art |= hidden;
            frame.shown_art |= !hidden && layer_on;
        }
    }

    /// A routed tag settles the frame's group claim for the tag's layer if the claim is unsettled.
    fn reopen_claim(&mut self, layer_on: bool) {
        if self.check_reopen
            && let Some(frame) = self.frames.last_mut()
        {
            frame.claim.merge(Claim::for_layer(layer_on));
        }
    }

    /// A clip or a form begins. `one_group`: the builder can keep the art drawn in it as one group
    /// on one layer.
    fn open_frame(&mut self, one_group: bool) {
        if !self.check_reopen {
            return;
        }
        if self.frames.len() >= MAX_STATES {
            self.reopen_unsafe = true;
            return;
        }
        self.frames.push(ReopenFrame { one_group, ..ReopenFrame::default() });
    }

    /// Close the clips and forms past the first `keep`. A kept group blocks reopening if its
    /// possible layers include a visible layer for hidden art or a hidden layer for visible art.
    /// A frame with art passes its art and settles the enclosing frame's unsettled claims.
    /// An empty frame adds its possible layers to the enclosing group claim if it is unsettled.
    /// The interpreter can omit the inner clip and route its tags directly to the enclosing frame.
    fn close_frames(&mut self, keep: usize) {
        while self.frames.len() > keep {
            let Some(mut frame) = self.frames.pop() else { break };
            // A group nothing claimed goes to the layer of the content it ends in.
            if let (_, Some(route)) = self.reopen_level() {
                frame.claim.merge(Claim::for_layer(route));
            }
            let on = frame.claim.on || frame.first_art.on;
            let off = frame.claim.off || frame.first_art.off;
            self.reopen_unsafe |= frame.one_group && ((frame.hidden_art && on) || (frame.shown_art && off));
            if let Some(outer) = self.frames.last_mut() {
                // Art no tag routes settles nothing.
                let claim = Claim { on, off, settled: frame.art && (on || off) };
                outer.claim.merge(claim);
                if claim.settled {
                    outer.first_art.merge(claim);
                }
                outer.art |= frame.art;
                outer.hidden_art |= frame.hidden_art;
                outer.shown_art |= frame.shown_art;
            }
        }
    }

    /// Evaluate a group or membership dictionary before applying inherited visibility.
    fn optional_content_visible(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>) -> bool {
        self.content_visible(d, id, self.all_on)
    }

    fn content_visible(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>, all_on: bool) -> bool {
        self.marked_on(d, id, &|i| all_on || !self.off.contains(i), !all_on)
    }

    /// Whether content marked with the group or membership dictionary `d` (`id`) is on where `on`
    /// tells the groups that are. `expressions`: a membership's visibility expression decides first.
    fn marked_on(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>, on: &dyn Fn(&ObjectIdentifier) -> bool, expressions: bool) -> bool {
        match id {
            Some(id) if !is_membership(d, Some(id)) => on(&id),
            _ => {
                if expressions && let Some(on) = d.get::<Array<'_>>(b"VE").and_then(|expr| self.visibility_expression(&expr, on, 0)) {
                    return on;
                }
                let ids: Vec<ObjectIdentifier> = match d.get::<Array<'_>>(b"OCGs") {
                    Some(a) => a.raw_iter().filter_map(|i| i.as_obj_ref()).map(ObjectIdentifier::from).collect(),
                    None => d.get_ref(b"OCGs").map(ObjectIdentifier::from).into_iter().collect(),
                };
                ids.is_empty()
                    || match d.get::<Name<'_>>(b"P").as_deref() {
                        Some(b"AllOn") => ids.iter().all(on),
                        Some(b"AnyOff") => !ids.iter().all(on),
                        Some(b"AllOff") => !ids.iter().any(on),
                        _ => ids.iter().any(on),
                    }
            }
        }
    }

    fn begin_tagged_content(&mut self, dict: &Dict<'_>, id: ObjectIdentifier) -> Option<usize> {
        let on = self.optional_content_visible(dict, Some(id));
        self.begin(on);
        let group = self.ocgs.group_of(dict, Some(id), self.xref);
        let seen = self.see(dict, Some(id));
        let group = group.map(|g| seen.map_or(g, |seen| self.ocgs.layer_for(g, seen)));
        // An all-on copy routes every tag to its first group, which claims an open clip or form
        // even when the tag draws nothing.
        if group.is_some() {
            self.reopen_claim(self.ocgs.layer_visible(group));
        }
        if !self.all_on && dict.get::<Name<'_>>(b"Type").as_deref() == Some(b"OCMD") {
            let routed_on = self.ocgs.layer_visible(group);
            let reopened_on = self.content_visible(dict, Some(id), true);
            // The builder can route to only one layer at a time. A changed policy cannot
            // be recovered reliably by its first group, especially across nested tags.
            self.reopen_unsafe |= on != reopened_on || (reopened_on && self.is_visible() != routed_on);
            if self.is_visible() && !routed_on {
                // Visible membership artwork inherits its enclosing route when the first
                // member's layer would hide it in the original configuration.
                self.reopen_route(dict, Some(id), None);
                return None;
            }
        }
        self.route_content(dict, Some(id), group);
        group
    }

    /// The art of the current level, marked with `dict` (`id`), goes to the layer of `group`.
    fn route_content(&mut self, dict: &Dict<'_>, id: Option<ObjectIdentifier>, group: Option<usize>) {
        if let Some(layer) = self.layers.last_mut() {
            *layer = group.or(*layer);
        }
        // Art hidden by an enclosing tag can reopen onto this group's visible layer. That is
        // checked where art is drawn, so a tag that draws nothing does not block the reopen.
        let layer_on = self.ocgs.layer_visible(group);
        self.reopen_route(dict, id, Some(layer_on));
        if !self.ocgs.layer_prints(group) {
            self.out.withheld.extend(group);
        }
        if !layer_on {
            self.out.hidden.extend(group);
            if !self.all_on {
                self.out.undrawn.extend(group);
            }
        }
    }

    /// A form or image (its dictionary: `xobject`) that is visible begins here. When it has a group or
    /// membership dictionary of its own (ISO 32000-1, 8.11.3.3), it is a level: → how many levels are
    /// round it, for [`Self::end_xobject`].
    ///
    /// Its art stays on the layer of the art round it when that shows and prints as the file does.
    /// Otherwise it goes to the layer that a tag of its group would put it on, if that one does.
    fn begin_xobject(&mut self, xobject: &Dict<'_>) -> Option<usize> {
        let oc = xobject.get::<Dict<'_>>(b"OC")?;
        let id = xobject.get_ref(b"OC").map(ObjectIdentifier::from);
        let levels = self.visible.len();
        self.begin(true);
        let group = self.ocgs.group_of(&oc, id, self.xref).map(|g| self.ocgs.first_on(&oc, id, g));
        let layer = group.zip(self.see(&oc, id)).and_then(|(g, seen)| self.xobject_layer(g, seen, is_membership(&oc, id)));
        if layer.is_some() {
            self.reopen_claim(self.ocgs.layer_visible(layer));
            self.route_content(&oc, id, layer);
            if !self.ocgs.layer_prints(layer) {
                self.out.withheld_xobjects.extend(layer);
            }
        }
        self.out.tags.push((Mark::xobject(xobject), layer));
        Some(levels)
    }

    /// The form or image that [`Self::begin_xobject`] began in `levels` levels ends. The interpreter ends
    /// one level with it. Those that its content leaves open beyond that one hide the art after it as
    /// they did, up to their `EMC`, but that art goes to the layer of the art round the form.
    fn end_xobject(&mut self, levels: usize) {
        if self.visible.len() <= levels {
            return;
        }
        self.end();
        let round = levels.checked_sub(1);
        let seen = round.and_then(|i| self.seen.get(i)).copied().unwrap_or(Seen { shows: true, prints: true });
        let layer = round.and_then(|i| self.layers.get(i)).copied().flatten();
        let route = round.and_then(|i| self.reopen.get(i)).and_then(|(_, route)| *route);
        for (open, &on) in self.seen.iter_mut().skip(levels).zip(self.visible.iter().skip(levels)) {
            *open = Seen { shows: seen.shows && on, prints: seen.prints && on };
        }
        self.layers.iter_mut().skip(levels).for_each(|open| *open = layer);
        self.reopen.iter_mut().skip(levels).for_each(|open| open.1 = route);
    }

    /// The layer for a form or image of group `g` that is `seen` so, `None` to keep it on the layer of
    /// the art round it. `membership`: a membership dictionary names the group. Its art stays there
    /// when only the group's view state would hide it, as tagged art does.
    fn xobject_layer(&mut self, g: usize, seen: Seen, membership: bool) -> Option<usize> {
        let round = self.layers.last().copied().flatten();
        if self.ocgs.layer_shows_as(round, seen) || (membership && !seen.shows) {
            return None;
        }
        let layer = Some(self.ocgs.layer_for(g, seen));
        layer.filter(|_| self.ocgs.layer_shows_as(layer, seen))
    }

    /// Walk a form drawn inside hidden content, which the interpreter leaves out, for art an
    /// all-on copy would draw onto a visible layer. The scan's records of the page stay as
    /// they are; content past the walk's limits cannot certify the copy.
    fn reopen_hidden_form(&mut self, form: &Stream<'p>, res: &Resources<'p>, depth: u32, text_mode: i64) {
        let dict = form.dict();
        let levels = self.visible.len();
        let frames = self.frames.len();
        self.begin(true);
        let drawn = self.reopen_xobject_on(dict);
        if let Some(top) = self.reopen.last_mut() {
            top.0 &= drawn;
        }
        if self.reopen_level().0 {
            self.open_frame(dict.contains_key(b"Group"));
            let complete = self.walk_hidden_form(form, res, depth, text_mode);
            self.reopen_unsafe |= !complete;
        }
        self.close_frames(frames);
        self.end_past(levels);
    }

    /// [`Self::reopen_hidden_form`]'s walk: `false` when the form could not be read whole.
    fn walk_hidden_form(&mut self, form: &Stream<'p>, res: &Resources<'p>, depth: u32, mut text_mode: i64) -> bool {
        if depth >= MAX_DEPTH {
            return false;
        }
        let remaining = self.max_nested_content.saturating_sub(self.hidden_content).min(self.max_form_bytes);
        let Ok(data) = form.decoded_within(remaining) else { return false };
        // A bounded filtered decode may return a prefix at the limit.
        if data.len() > remaining || (!form.filters().is_empty() && data.len() >= remaining) {
            return false;
        }
        self.hidden_content = self.hidden_content.saturating_add(data.len());
        let dict = form.dict();
        let own = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
        let inner = Resources::from_scope(own, res.clone());
        // An `EMC` in the form never ends content tagged outside it.
        let levels = self.visible.len();
        // Each `q` saves the open frame count and the text rendering mode.
        let mut saved = Vec::new();
        let mut skipped_saves = 0usize;
        let mut has_path = false;
        // `W` or `W*` makes the path being built a clip once it is painted.
        let mut clip = false;
        let mut text_clip = TextClip::default();
        let mut iter = TypedIter::new(&data);
        while let Some(op) = iter.next() {
            if self.reopen_unsafe {
                return true;
            }
            self.hidden_ops += 1;
            if self.hidden_ops > self.max_ops {
                return false;
            }
            let begun = has_path;
            if let Some(sides) = path_paint(&op, &mut has_path) {
                if sides != [false; 2] {
                    self.reopen_drawn();
                }
                // The interpreter sets no clip for an empty path.
                if std::mem::take(&mut clip) && begun {
                    self.open_frame(false);
                }
            }
            match op {
                TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                    self.begin(true);
                    if let Some((dict, id)) = marked_content_oc(bdc.1, &inner) {
                        // An all-on copy routes the tag to its first group, as `begin_tagged_content` does.
                        let layer_on = self.ocgs.routed_layer_visible(&dict, id, self.xref);
                        if let Some(layer_on) = layer_on {
                            self.reopen_claim(layer_on);
                        }
                        self.reopen_route(&dict, Some(id), layer_on);
                    }
                }
                TypedInstruction::BeginMarkedContent(_) => self.begin(true),
                TypedInstruction::EndMarkedContent(_) if self.visible.len() > levels => self.end(),
                TypedInstruction::SaveState(_) if saved.len() < MAX_STATES => saved.push((self.frames.len(), text_mode)),
                TypedInstruction::SaveState(_) => skipped_saves += 1,
                TypedInstruction::RestoreState(_) if skipped_saves > 0 => skipped_saves -= 1,
                TypedInstruction::RestoreState(_) => {
                    if let Some((frames, mode)) = saved.pop() {
                        self.close_frames(frames);
                        text_mode = mode;
                    }
                }
                TypedInstruction::ClipNonZero(_) | TypedInstruction::ClipEvenOdd(_) => clip = true,
                TypedInstruction::BeginText(_) => text_clip.begin(),
                TypedInstruction::EndText(_) if text_clip.end() => self.open_frame(false),
                TypedInstruction::TextRenderingMode(mode) => text_mode = mode.0.as_i64(),
                TypedInstruction::Shading(_) => self.reopen_drawn(),
                TypedInstruction::ShowText(_)
                | TypedInstruction::ShowTexts(_)
                | TypedInstruction::NextLineAndShowText(_)
                | TypedInstruction::ShowTextWithParameters(_)
                    if self.reopen_level().0 && shows_glyphs(&op) =>
                {
                    self.follow_hidden_text(&mut text_clip, text_mode);
                }
                TypedInstruction::InlineImage(i) => self.reopen_drawn_xobject(i.0.dict()),
                TypedInstruction::XObject(x) => {
                    if let Some(s) = inner.get_x_object(x.0) {
                        self.hidden_xobject(&s, &inner, depth, text_mode);
                    }
                }
                _ => {}
            }
        }
        blank_tail(data.get(iter.committed()..).unwrap_or_default())
    }

    fn follow_hidden_text(&mut self, text_clip: &mut TextClip, mode: i64) {
        text_clip.show(mode);
        match mode {
            3 => {}
            // The hidden walk does not track fonts. Type 3 glyphs can paint in mode 7.
            7 => self.reopen_unsafe = true,
            _ => self.reopen_drawn(),
        }
    }

    /// An XObject drawn in hidden content, which the interpreter leaves out and an all-on copy
    /// draws.
    fn hidden_xobject(&mut self, xobject: &Stream<'p>, res: &Resources<'p>, depth: u32, text_mode: i64) {
        if !self.check_reopen || self.reopen_unsafe {
            return;
        }
        let d = xobject.dict();
        match d.get::<Name<'_>>(b"Subtype").as_deref() {
            Some(b"Image") => self.reopen_drawn_xobject(d),
            Some(b"Form") if d.get::<[f32; 4]>(b"BBox").is_some() => self.reopen_hidden_form(xobject, res, depth + 1, text_mode),
            _ => {}
        }
    }

    /// An image (`dict`) drawn in hidden content: [`Self::reopen_drawn`] unless its own group
    /// leaves it out of an all-on copy too.
    fn reopen_drawn_xobject(&mut self, dict: &Dict<'_>) {
        if self.reopen_xobject_on(dict) {
            self.reopen_drawn();
        }
    }

    /// Whether an XObject's own `/OC` (in `dict`) leaves it in an all-on copy.
    fn reopen_xobject_on(&self, dict: &Dict<'_>) -> bool {
        let id = dict.get_ref(b"OC").map(ObjectIdentifier::from);
        dict.get::<Dict<'_>>(b"OC").is_none_or(|oc| self.content_visible(&oc, id, true))
    }

    /// Record artwork that would lose its own visibility state in an all-on reopen.
    fn note_xobject_visibility(&mut self, dict: &Dict<'_>, inherited: (bool, bool)) -> bool {
        let (mut visible, mut reopened) = inherited;
        if let Some(oc) = dict.get::<Dict<'_>>(b"OC") {
            let id = dict.get_ref(b"OC").map(ObjectIdentifier::from);
            visible = visible && self.optional_content_visible(&oc, id);
            reopened = reopened && self.content_visible(&oc, id, true);
        }
        self.reopen_unsafe |= !self.all_on && visible != reopened;
        visible
    }

    /// A membership dictionary uses its visibility expression before its policy.
    /// Return no decision for an invalid expression so the ordinary policy still applies.
    fn visibility_expression(&self, expr: &Array<'_>, on: &dyn Fn(&ObjectIdentifier) -> bool, depth: usize) -> Option<bool> {
        const MAX_VISIBILITY_DEPTH: usize = 32;
        if depth > MAX_VISIBILITY_DEPTH {
            return None;
        }
        let mut entries = expr.raw_iter();
        let MaybeRef::NotRef(Object::Name(operator)) = entries.next()? else { return None };
        let mut values = entries.map(|entry| match entry {
            MaybeRef::Ref(reference) => {
                let id = reference.into();
                self.ocgs.catalog_ids.contains(&id).then(|| on(&id))
            }
            MaybeRef::NotRef(Object::Array(nested)) => self.visibility_expression(&nested, on, depth + 1),
            _ => None,
        });
        let first = values.next()??;
        match operator.as_ref() {
            b"And" => values.try_fold(first, |all, value| Some(all & value?)),
            b"Or" => values.try_fold(first, |any, value| Some(any | value?)),
            b"Not" if values.next().is_none() => Some(!first),
            _ => None,
        }
    }

    fn state(&self) -> State<'p> {
        self.states.last().cloned().unwrap_or_default()
    }

    fn save(&mut self) {
        self.transfer_restore_uncertain |= self.states.len() >= 4096 || self.state().variable_storage;
        // Past this many nested states the new ones are not kept (a stream of `q` is cheap to write
        // and holds a state each); their `Q`s are counted off first.
        if self.states.len() >= MAX_STATES {
            self.unkept = self.unkept.saturating_add(1);
            return;
        }
        self.states.push(self.state());
    }

    /// The interpreter never pops its first state.
    fn restore(&mut self) {
        if self.unkept > 0 {
            self.unkept -= 1;
        } else if self.states.len() > 1 {
            self.states.pop();
            self.close_frames(self.state().frames);
        }
    }

    /// `Q`. The interpreter ignores one with no `q` before it in its content stream.
    fn restore_in_stream(&mut self) {
        let (states, unkept) = self.stream_floor;
        if self.unkept > unkept || self.states.len() > states {
            self.restore();
        }
    }

    /// How many states are saved now: those kept, and those past [`MAX_STATES`].
    fn saves(&self) -> (usize, usize) {
        (self.states.len(), self.unkept)
    }

    /// A content stream ends: restore what it left saved, down to the `saves` before it
    /// ([`Self::saves`]).
    fn end_stream(&mut self, saves: (usize, usize)) {
        self.states.truncate(saves.0);
        self.unkept = saves.1;
    }

    /// A clip is set in the current state, or a form's box clips its content ([`Self::open_frame`]).
    fn open_state_frame(&mut self, one_group: bool) {
        self.open_frame(one_group);
        let frames = self.frames.len();
        if let Some(state) = self.states.last_mut() {
            state.frames = frames;
        }
    }

    fn overprinting(&mut self, on: bool) {
        self.out.overprints |= on;
        self.out.zero_mode |= on && !self.state().nonzero;
    }

    /// Lines stroked now have round caps, or not.
    fn set_round_caps(&mut self, round: bool) {
        if let Some(state) = self.states.last_mut() {
            state.round_caps = round;
        }
    }

    /// A path operator draws the current path: its fill, its stroke, or one after the other.
    fn path_drawn(&mut self, fills: bool, strokes: bool) {
        if fills {
            self.painted(false);
        }
        if strokes {
            self.painted(true);
        }
    }

    /// The interpreter draws a path: a fill (or a `stroke`) of the current one.
    fn painted(&mut self, stroke: bool) {
        if !self.is_visible() {
            return;
        }
        let s = self.state();
        let on = if stroke { s.stroke } else { s.fill };
        self.overprinting(on);
        let k = self.out.paints.len();
        self.out.paints.push(on);
        self.out.texts.push(std::mem::take(&mut self.text));
        self.end_text_run(k);
        // Whether a stroke draws depends on the graphics state it is drawn in.
        if self.doubted_forms > 0 || self.states.len() >= MAX_INTERPRETER_SAVED_STATES {
            self.out.doubt(k);
        }
        self.inks_cut |= !self.out.paint_inks.set(k, s.inks[usize::from(stroke)]);
        self.inks_cut |= !self.out.text_inks.set(k, std::mem::take(&mut self.text_inks).map(RunInk::ink));
    }

    /// Keep what the text before the `k`-th path is ([`Scan::see_through_text`]).
    fn end_text_run(&mut self, k: usize) {
        let (_, with_opaque, filled) = self.painted_text.take().unwrap_or_default();
        let Some((text, object)) = self.see_through_text.take() else { return };
        self.see_through_text_cut |= self.out.see_through_text.len() >= max_see_through_runs();
        if self.see_through_text_cut {
            self.out.see_through_text = Vec::new();
            return;
        }
        self.out.see_through_text.push(SeeThroughRun { before: k, text: SeeThroughText { with_opaque, filled, ..text }, object });
    }

    /// The interpreter shows text. An operator without a glyph (`() Tj`) draws nothing: its graphics
    /// state counts for none of the text around it.
    fn shown(&mut self, op: &TypedInstruction<'_, '_>, res: &Resources<'p>, depth: u32, text_clip: &mut TextClip) {
        if !shows_glyphs(op) {
            return;
        }
        if self.check_reopen
            && self.reopen_level().0
            && let Some(state) = self.states.last()
        {
            let mode = state.images.text_mode;
            text_clip.show(mode);
            if mode != 3 && (mode != 7 || state.images.font.is_some()) {
                self.reopen_drawn();
            }
        }
        if !self.is_visible() {
            return;
        }
        let s = self.state();
        // Past the interpreter's limit on saved states, its mode may be another one.
        text_clip.shown |= (4..=7).contains(&s.images.text_mode) || !self.follows_state();
        self.text_images(&s.images, op, res, depth);
        self.overprinting(s.fill || s.stroke);
        let now = TextOverprint::All { fill: s.fill, stroke: s.stroke };
        self.text = if self.text == TextOverprint::None || self.text == now { now } else { TextOverprint::Mixed };
        let (fills, strokes) = s.text_paints();
        if fills || strokes {
            let object = self.text_object;
            for seen in [&mut self.painted_text, &mut self.page_painted_text] {
                let filled = fills || seen.is_some_and(|(_, _, filled)| filled);
                *seen = Some((object, seen.is_none_or(|(of, one, _)| one && of == object), filled));
            }
        }
        // Only text that shows what is below it can composite with itself.
        if s.text_composites() {
            let now = SeeThroughText {
                knockout: s.text_knockout,
                one_object: true,
                with_opaque: true,
                fill_stroke: fills && strokes,
                stroke_only: strokes && !fills,
                filled: fills,
            };
            let object = self.text_object;
            for seen in [&mut self.see_through_text, &mut self.page_see_through_text] {
                *seen = Some((seen.map_or(now, |(before, of)| before.and(now, of == object)), object));
            }
        }
        // Text painted with a pattern isn't followed, so only the color spaces' inks count.
        for (run, inks) in self.text_inks.iter_mut().zip(s.inks) {
            *run = run.and(inks.space);
        }
    }

    /// The color space of fills (or of `stroke`s) is in ink `ink` from now on.
    fn set_space(&mut self, stroke: bool, ink: Option<u32>) {
        if let Some(s) = self.states.last_mut() {
            s.inks[usize::from(stroke)].space = ink;
        }
    }

    /// The pattern of fills (or of `stroke`s) is in ink `ink` from now on.
    fn set_pattern(&mut self, stroke: bool, ink: Option<u32>) {
        if let Some(s) = self.states.last_mut() {
            s.inks[usize::from(stroke)].pattern = ink;
        }
    }

    /// The ink of color space `name` (`cs`, `CS`): a Separation or DeviceN space of the resources.
    /// The names the interpreter reads as device and pattern spaces come first, as it reads them.
    fn space_ink(&mut self, name: &Name<'_>, res: &Resources<'_>) -> Option<u32> {
        if matches!(name.as_ref(), b"DeviceRGB" | b"RGB" | b"DeviceGray" | b"G" | b"DeviceCMYK" | b"CMYK" | b"CalCMYK" | b"Pattern") {
            return None;
        }
        self.ink_of(&res.get_color_space(name)?)
    }

    /// A paint selection changes one side of the graphics state. Shading dictionaries
    /// are returned for the page ink scan, and tiling streams are kept until paint.
    fn pattern_selection(op: &TypedInstruction<'_, '_>, res: &Resources<'p>) -> Option<(bool, Option<Object<'p>>)> {
        Some(match op {
            TypedInstruction::NonStrokeColorNamed(c) => (false, c.1.and_then(|name| res.get_pattern(name))),
            TypedInstruction::StrokeColorNamed(c) => (true, c.1.and_then(|name| res.get_pattern(name))),
            TypedInstruction::ColorSpaceNonStroke(cs) if !is_pattern_space(cs.0, res) => (false, None),
            TypedInstruction::ColorSpaceStroke(cs) if !is_pattern_space(cs.0, res) => (true, None),
            TypedInstruction::NonStrokeColor(_)
            | TypedInstruction::NonStrokeColorDeviceGray(_)
            | TypedInstruction::NonStrokeColorDeviceRgb(_)
            | TypedInstruction::NonStrokeColorCmyk(_) => (false, None),
            TypedInstruction::StrokeColor(_)
            | TypedInstruction::StrokeColorDeviceGray(_)
            | TypedInstruction::StrokeColorDeviceRgb(_)
            | TypedInstruction::StrokeColorCmyk(_) => (true, None),
            _ => return None,
        })
    }

    fn set_tiling(slot: &mut Option<TilingPaint<'p>>, pattern: Option<Object<'p>>, depth: u32) -> Option<Dict<'p>> {
        *slot = None;
        match pattern {
            Some(Object::Stream(stream)) => {
                *slot = Some(TilingPaint { stream: Rc::new(stream), depth });
                None
            }
            Some(Object::Dict(shading)) => Some(shading),
            _ => None,
        }
    }

    /// Inspect a tiling cell when it paints. Its operations never affect page alignment.
    fn paint_patterns(&mut self, state: &ImageState<'p>, sides: [bool; 2], parent: &Resources<'p>) {
        for (used, selection) in sides.into_iter().zip(&state.tiling) {
            if let (true, Some(tile)) = (used, selection) {
                self.pattern_images(&tile.stream, parent, tile.depth);
            }
        }
    }

    fn pattern_images(&mut self, pattern: &Stream<'p>, parent: &Resources<'p>, depth: u32) {
        if depth >= MAX_DEPTH {
            self.reopen_unsafe = true;
            return;
        }
        let key = pattern.cache_key();
        if let Some(read) = self.out.pattern_mixed_images.get(&key) {
            if read.depth <= depth {
                return;
            }
        } else if self.out.pattern_mixed_images.len() >= MAX_INKS {
            self.reopen_unsafe = true;
            return;
        }
        // Enter before descending to break cycles. A shallower visit can read forms that
        // the earlier visit reached at the depth limit.
        let previous = self.out.pattern_mixed_images.insert(key, PatternImages { depth, images: HashSet::new() });
        let resources = Resources::from_scope(Some(pattern.dict().get::<Dict<'_>>(b"Resources").unwrap_or_default()), parent.clone());
        let mut spaces = ScopedImageSpaces { mixed: previous.map_or_else(HashSet::new, |read| read.images), ..ScopedImageSpaces::default() };
        self.scan_nested_stream(pattern, &resources, depth, &mut spaces, ImageState::default());
        self.out.pattern_mixed_images.insert(key, PatternImages { depth, images: spaces.mixed });
    }

    /// A partial read can still supply ink diagnostics, but cannot certify an all-on reopen.
    fn scan_nested_stream(
        &mut self,
        stream: &Stream<'p>,
        res: &Resources<'p>,
        depth: u32,
        images: &mut ScopedImageSpaces,
        state: ImageState<'p>,
    ) -> Option<usize> {
        let decoded = self.nested_stream_images(stream, res, depth, images, state);
        self.reopen_unsafe |= decoded.is_none();
        decoded
    }

    fn nested_stream_images(
        &mut self,
        stream: &Stream<'p>,
        res: &Resources<'p>,
        depth: u32,
        images: &mut ScopedImageSpaces,
        mut state: ImageState<'p>,
    ) -> Option<usize> {
        if depth >= MAX_DEPTH || self.nested_ops >= self.max_ops || self.nested_content >= self.max_nested_content {
            return None;
        }
        let remaining = self.max_nested_content.saturating_sub(self.nested_content).min(self.max_form_bytes);
        let data = stream.decoded_within(remaining).ok()?;
        // Unfiltered streams can borrow their full bytes even when the decode limit is smaller.
        if data.len() > remaining {
            return None;
        }
        self.nested_content = self.nested_content.saturating_add(data.len());
        let mut saved = Vec::new();
        let mut skipped_saves = 0usize;
        let mut visibility = Vec::new();
        let mut has_path = false;
        let mut iter = TypedIter::new(&data);
        while let Some(op) = iter.next() {
            self.nested_ops += 1;
            if self.nested_ops > self.max_ops {
                return None;
            }
            let (visible, reopened) = visibility.last().copied().unwrap_or((true, true));
            let sides = path_paint(&op, &mut has_path).unwrap_or_default();
            let paint = sides != [false; 2] || matches!(op, TypedInstruction::Shading(_));
            if visible && paint {
                self.paint_mask(state.mask);
                self.paint_patterns(&state, sides, res);
            }
            // The builder does not route marked content in pattern cells, masks or glyphs
            // to document layers. Keep its original visibility in the nested artwork.
            self.reopen_unsafe |= visible != reopened
                && (paint
                    || matches!(
                        op,
                        TypedInstruction::ShowText(_)
                            | TypedInstruction::ShowTexts(_)
                            | TypedInstruction::NextLineAndShowText(_)
                            | TypedInstruction::ShowTextWithParameters(_)
                    ));
            if let Some((stroke, selection)) = Self::pattern_selection(&op, res) {
                Self::set_tiling(&mut state.tiling[usize::from(stroke)], selection, depth + 1);
            }
            match op {
                TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                    let pair = marked_content_oc(bdc.1, res).map_or((visible, reopened), |(dict, id)| {
                        (visible && self.optional_content_visible(&dict, Some(id)), reopened && self.content_visible(&dict, Some(id), true))
                    });
                    visibility.push(pair);
                }
                TypedInstruction::BeginMarkedContent(_) => visibility.push((visible, reopened)),
                TypedInstruction::EndMarkedContent(_) => {
                    visibility.pop();
                }
                TypedInstruction::InlineImage(i) if self.note_xobject_visibility(i.0.dict(), (visible, reopened)) => {
                    self.paint_image_mask(i.0.dict(), state.mask);
                    self.nested_image_inks(i.0, res, images);
                }
                TypedInstruction::XObject(x) if visible || reopened => {
                    self.nested_xobject_images(x.0, res, depth, images, &state, (visible, reopened));
                }
                TypedInstruction::SaveState(_) if saved.len() < MAX_STATES => saved.push(state.clone()),
                TypedInstruction::SaveState(_) => skipped_saves += 1,
                TypedInstruction::RestoreState(_) if skipped_saves > 0 => skipped_saves -= 1,
                TypedInstruction::RestoreState(_) => state = saved.pop().unwrap_or(state),
                TypedInstruction::TextFont(t) => state.font = self.select_type3(res.get_font(t.0), t.0, b" 1 Tf", res),
                TypedInstruction::TextRenderingMode(mode) => state.text_mode = mode.0.as_i64(),
                TypedInstruction::SetGraphicsState(gs) => {
                    if let Some(gs_dict) = res.get_ext_g_state(gs.0) {
                        self.graphics_state_images(&mut state, gs.0, &gs_dict, res, depth + 1);
                    }
                }
                TypedInstruction::ShowText(_)
                | TypedInstruction::ShowTexts(_)
                | TypedInstruction::NextLineAndShowText(_)
                | TypedInstruction::ShowTextWithParameters(_)
                    if visible =>
                {
                    self.text_images(&state, &op, res, depth + 1)
                }
                _ => {}
            }
        }
        // A bounded filtered decode may return a prefix at the limit.
        ((data.len() < remaining || stream.filters().is_empty()) && blank_tail(data.get(iter.committed()..).unwrap_or_default()))
            .then_some(data.len())
    }

    fn nested_xobject_images(
        &mut self,
        name: &Name<'_>,
        res: &Resources<'p>,
        depth: u32,
        images: &mut ScopedImageSpaces,
        state: &ImageState<'p>,
        visible: (bool, bool),
    ) {
        let Some(st) = res.get_x_object(name) else { return };
        let dict = st.dict();
        match dict.get::<Name<'_>>(b"Subtype").as_deref() {
            Some(b"Image") if self.note_xobject_visibility(dict, visible) => {
                self.paint_image_mask(dict, state.mask);
                self.nested_image_inks(&st, res, images);
            }
            Some(b"Form") if dict.get::<[f32; 4]>(b"BBox").is_some() && self.note_xobject_visibility(dict, visible) => {
                let resources = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
                let inner = Resources::from_scope(resources, res.clone());
                let mut state = state.clone();
                self.enter_form_mask(dict, &mut state.mask);
                self.scan_nested_stream(&st, &inner, depth + 1, images, state);
            }
            _ => {}
        }
    }

    fn nested_image_inks(&mut self, st: &Stream<'_>, res: &Resources<'p>, images: &mut ScopedImageSpaces) {
        if self.nested_image_notes >= MAX_NESTED_IMAGE_NOTES {
            return;
        }
        let Some(name) = crate::import_image::resource_name(st) else { return };
        let space = res.get_color_space(&name);
        let key = image_key(st);
        let added = if crate::import_image::mixed_ink_space(space.as_ref()).is_some() { images.mixed.insert(key) } else { images.other.insert(key) };
        self.nested_image_notes += usize::from(added);
    }

    fn begin_nested_image_read(&mut self, scope: NestedImageRead, resources: u128, depth: u32) -> bool {
        let at_capacity = self.nested_image_reads.len() >= MAX_INKS;
        match self.nested_image_reads.entry((scope, resources)) {
            std::collections::hash_map::Entry::Occupied(mut read) if *read.get() > depth => *read.get_mut() = depth,
            std::collections::hash_map::Entry::Vacant(read) if !at_capacity => {
                read.insert(depth);
            }
            std::collections::hash_map::Entry::Vacant(_) => {
                self.reopen_unsafe = true;
                return false;
            }
            std::collections::hash_map::Entry::Occupied(_) => return false,
        }
        true
    }

    fn select_type3(&mut self, font: Option<Dict<'p>>, name: &Name<'_>, operator: &[u8], res: &Resources<'p>) -> Option<u128> {
        let font = font.filter(|font| font.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Type3"))?;
        let key = font.cache_key();
        if self.selected_fonts.len() < MAX_INKS {
            self.selected_fonts.entry(key).or_insert_with(|| SelectedType3 { font, select: font_selection(name, operator), resources: res.clone() });
        }
        Some(key)
    }

    fn graphics_state_images(&mut self, selection: &mut ImageState<'p>, name: &Name<'_>, state: &Dict<'p>, res: &Resources<'p>, depth: u32) {
        if state.contains_key(b"SMask") && state.get::<Name<'_>>(b"SMask").is_none_or(|name| name.as_ref() == b"None") {
            selection.mask = self.select_mask(state, res, depth);
        }
        let font = state.get::<Array<'_>>(b"Font").and_then(|font| {
            let mut entries = font.iter::<Object<'_>>();
            let dict = entries.next()?.into_dict()?;
            entries.next()?.into_number()?;
            Some(dict)
        });
        if let Some(font) = font {
            selection.font = self.select_type3(Some(font), name, b" gs", res);
        }
    }

    fn text_images(&mut self, state: &ImageState<'p>, op: &TypedInstruction<'_, '_>, parent: &Resources<'p>, depth: u32) {
        // Type 3 glyphs ignore clipping-only mode and still draw. Invisible text
        // draws neither the glyph procedure nor its current mask.
        if state.text_mode == 3
            || (state.font.is_none() && (state.text_mode == 7 || (state.mask.is_none() && state.tiling.iter().all(Option::is_none))))
        {
            return;
        }
        let mut codes = [false; 256];
        let mut unique = Vec::new();
        let mut has_text = false;
        let mut add_codes = |text: &[u8]| {
            has_text |= !text.is_empty();
            if state.font.is_some() && unique.len() < codes.len() {
                for &code in text {
                    if !std::mem::replace(&mut codes[usize::from(code)], true) {
                        unique.push(code);
                    }
                }
            }
        };
        match op {
            TypedInstruction::ShowText(text) => add_codes(text.0.as_bytes()),
            TypedInstruction::NextLineAndShowText(text) => add_codes(text.0.as_bytes()),
            TypedInstruction::ShowTextWithParameters(text) => add_codes(text.2.as_bytes()),
            TypedInstruction::ShowTexts(text) => {
                for item in text.0.iter::<Object<'_>>() {
                    if let Object::String(text) = item {
                        add_codes(text.as_bytes());
                    }
                }
            }
            _ => return,
        }
        if has_text {
            self.paint_mask(state.mask);
            let sides = match (state.font, state.text_mode) {
                (None, 1 | 5) => [false, true],
                (None, 2 | 6) => [true, true],
                _ => [true, false],
            };
            self.paint_patterns(state, sides, parent);
            if let Some(font) = state.font {
                self.shown_type3(font, &unique, parent, depth);
            }
        }
    }

    fn shown_type3(&mut self, key: u128, codes: &[u8], parent: &Resources<'p>, depth: u32) {
        let Some(selected) = self.selected_fonts.get(&key).cloned() else {
            self.reopen_unsafe = true;
            return;
        };
        let Some(procedures) = selected.font.get::<Dict<'_>>(b"CharProcs") else { return };
        if !self.out.type3_image_spaces.contains_key(&key) {
            let encoding = self.type3_encoding(&selected.font, &procedures, &selected.resources);
            self.out.type3_image_spaces.insert(
                key,
                Type3ImageFont {
                    select: selected.select,
                    resources: selected.resources,
                    encoding,
                    procedures: HashMap::new(),
                    probe_codes: BTreeMap::new(),
                },
            );
        }
        let font_resources = selected.font.get::<Dict<'_>>(b"Resources");
        for &code in codes {
            let Some(name) = self.out.type3_image_spaces.get(&key).and_then(|font| font.encoding.get(&code)).cloned() else { continue };
            let procedure = hash128(name.as_str());
            let Some(stream) = procedures.get::<Stream<'_>>(name.as_ref()) else { continue };
            let own = stream.dict().get::<Dict<'_>>(b"Resources").or_else(|| font_resources.clone());
            let resources = Resources::from_scope(own, parent.clone());
            if !self.begin_nested_image_read(NestedImageRead::Type3Procedure(key, procedure), resource_key(&resources), depth) {
                continue;
            }
            let mut spaces = ScopedImageSpaces::default();
            let decoded = self.scan_nested_stream(&stream, &resources, depth + 1, &mut spaces, ImageState::default());
            if !spaces.mixed.is_empty() {
                self.note_type3_procedure(key, (code, procedure), spaces, &selected.font, &stream, decoded);
            }
        }
    }

    fn note_type3_procedure(
        &mut self,
        key: u128,
        (code, procedure): (u8, u128),
        spaces: ScopedImageSpaces,
        dict: &Dict<'_>,
        stream: &Stream<'_>,
        decoded: Option<usize>,
    ) {
        let Some(font) = self.out.type3_image_spaces.get_mut(&key) else { return };
        font.procedures.entry(procedure).or_default().record(spaces);
        if font.probe_codes.values().any(|bound| *bound == procedure) {
            return;
        }
        // Type 3 fonts with a width table advance without reading any procedure artwork.
        let explicit_widths =
            dict.get::<usize>(b"FirstChar").is_some() && dict.get::<usize>(b"LastChar").is_some() && dict.get::<Array<'_>>(b"Widths").is_some();
        // Otherwise binding can decode this procedure once more. Charge its decoded length
        // and the maximum size of intermediate filter results to the nested scan budget.
        let cost = if explicit_widths {
            Some(0)
        } else {
            decoded.map(|bytes| bytes.saturating_add(stream.filters().len().saturating_sub(1).saturating_mul(self.max_form_bytes)))
        };
        if let Some(cost) = cost.filter(|cost| *cost <= self.max_nested_content.saturating_sub(self.nested_content)) {
            self.nested_content += cost;
            font.probe_codes.insert(code, procedure);
        }
    }

    fn type3_encoding(&mut self, font: &Dict<'p>, procedures: &Dict<'p>, res: &Resources<'p>) -> HashMap<u8, Name<'p>> {
        let Some(differences) = type3_differences(font) else {
            self.reopen_unsafe = true;
            return HashMap::new();
        };
        let mut encoding = if let Some(base) = type3_base_encoding(font) {
            let limit = MAX_INKS.saturating_sub(self.type3_base_names).min(1024);
            let mut keys = procedures.keys();
            let names: Vec<_> = keys
                .by_ref()
                .take(limit)
                .filter(|name| {
                    self.type3_base_names += 1;
                    let fits = name.as_ref().len() <= MAX_NAME_BYTES;
                    self.reopen_unsafe |= !fits;
                    fits
                })
                .collect();
            self.reopen_unsafe |= keys.next().is_some();
            base_procedures(&base, &names, self.xref, res)
        } else {
            let mut encoding = HashMap::new();
            if procedures.contains_key(b"notdef") {
                encoding.extend((1..=u8::MAX).map(|code| (code, Name::new_unescaped(b"notdef"))));
            }
            encoding.insert(0, Name::new_unescaped(b".notdef"));
            encoding
        };
        encoding.extend(differences);
        encoding
    }

    fn select_mask(&mut self, state: &Dict<'p>, res: &Resources<'p>, depth: u32) -> Option<MaskSelection> {
        let mask = state.get::<Dict<'_>>(b"SMask")?;
        let luminosity = match mask.get::<Name<'_>>(b"S").as_deref() {
            Some(b"Luminosity") => true,
            Some(b"Alpha") => false,
            _ => return None,
        };
        let id = ObjectIdentifier::from(mask.get_ref(b"G")?);
        let stream = mask.get::<Stream<'_>>(b"G")?;
        let dict = stream.dict();
        let resources = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
        let resources = Resources::from_scope(resources, res.clone());
        let key = (id, luminosity, resource_key(&resources));
        if let Some(&index) = self.mask_indices.get(&key) {
            return Some(MaskSelection::Tracked { index, depth });
        }
        if self.masks.len() >= MAX_INKS {
            return Some(MaskSelection::Untracked);
        }
        let index = self.masks.len();
        self.masks.push(MaskReading { id, luminosity, stream, resources });
        self.mask_indices.insert(key, index);
        Some(MaskSelection::Tracked { index, depth })
    }

    /// A transparency form composites through the inherited mask and clears it for its children.
    fn enter_form_mask(&mut self, dict: &Dict<'_>, mask: &mut Option<MaskSelection>) {
        if mask.is_some() && dict.get::<Dict<'_>>(b"Group").is_some() {
            self.paint_mask(mask.take());
        }
    }

    fn paint_image_mask(&mut self, dict: &Dict<'_>, mask: Option<MaskSelection>) {
        // The interpreter discards the graphics-state mask for images with their own transparency.
        if mask.is_some() && ![b"SMask".as_slice(), b"Mask", b"SMaskInData"].into_iter().any(|key| dict.contains_key(key)) {
            self.paint_mask(mask);
        }
    }

    fn paint_mask(&mut self, selection: Option<MaskSelection>) {
        let (index, depth) = match selection {
            Some(MaskSelection::Tracked { index, depth }) => (index, depth),
            Some(MaskSelection::Untracked) => {
                self.reopen_unsafe = true;
                return;
            }
            None => return,
        };
        // As with the resources, the interpreter starts the mask from where it
        // was selected, even if a deeper form paints through it.
        if self.begin_nested_image_read(NestedImageRead::Mask(index), 0, depth) {
            let Some(reading) = self.masks.get(index).cloned() else { return };
            if !self.note_xobject_visibility(reading.stream.dict(), (true, true)) {
                return;
            }
            let mut spaces = ScopedImageSpaces::default();
            self.scan_nested_stream(&reading.stream, &reading.resources, depth, &mut spaces, ImageState::default());
            // Still discover nested masks and fonts in alpha artwork. Only a luminosity
            // mask uses the colors of its own images.
            if reading.luminosity {
                self.out.mask_image_warnings.entry(reading.id).or_default().record(spaces);
            }
        }
    }

    fn note_type3_keys(&mut self, font: &Dict<'_>) {
        const MAX_TYPE3_CACHE_MAP: usize = 1 << 20;
        let key = font.cache_key();
        let first = hash128(&(key, skrifa::GlyphId::new(0)));
        if self.out.type3_cache_map.contains_key(&first) || self.out.type3_cache_map.len().saturating_add(257) > MAX_TYPE3_CACHE_MAP {
            return;
        }
        let to_unicode = font.get::<Object<'_>>(b"ToUnicode").is_some();
        for gid in 0..=256u32 {
            let hash = hash128(&(key, skrifa::GlyphId::new(gid)));
            self.out.type3_cache_map.insert(hash, (key, to_unicode));
        }
    }

    /// The ink of a shading (a dictionary or a stream): its color space's.
    fn shading_ink(&mut self, shading: &Object<'_>) -> Option<u32> {
        let (d, _) = dict_or_stream(shading)?;
        self.ink_of(&d.get::<Object<'_>>(b"ColorSpace")?)
    }

    /// The index in [`Scan::inks`] of color space `o` when it is a Separation or DeviceN array, its
    /// colorant names noted when new.
    fn ink_of(&mut self, o: &Object<'_>) -> Option<u32> {
        let Object::Array(a) = o else { return None };
        let (_, names) = ink_names(&mut a.flex_iter())?;
        if let Some(i) = self.ink_index.get(&names) {
            return Some(*i);
        }
        if self.out.inks.len() >= MAX_INKS {
            self.inks_cut = true;
            return None;
        }
        let i = u32::try_from(self.out.inks.len()).ok()?;
        self.ink_index.insert(names.clone(), i);
        self.out.inks.push(names);
        Some(i)
    }

    fn note_fonts(&mut self, res: &Resources<'_>) {
        if !self.font_dicts.insert(res.fonts.cache_key()) {
            return;
        }
        for key in res.fonts.keys() {
            if let Some(f) = res.fonts.get::<Dict<'_>>(key.as_ref())
                && let Some(name) = font_name(&f)
            {
                let is_type3 = f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3");
                let f_key = f.cache_key();
                if is_type3 {
                    self.note_type3_keys(&f);
                }
                // A font is noted once for the document, so its glyph procedures are read only the
                // first time any page or form lists it.
                self.fonts.entry(f_key).or_insert_with(|| {
                    let embedded = embeds_glyphs(&f);
                    let is_colour = is_type3 && sets_glyph_colors(&f);
                    let to_unicode = f.get::<Object<'_>>(b"ToUnicode").is_some();
                    FontNote { name, embedded, vertical: vertical_metrics(&f, embedded), is_type3, to_unicode, is_colour }
                });
            }
        }
    }

    /// An image drawn with `res` in scope, as the interpreter looks up its `/DefaultCMYK`.
    fn drawn_image(&mut self, st: &Stream<'_>, res: &Resources<'p>) {
        let id = st.dict().obj_id();
        let name = crate::import_image::resource_name(st);
        let space = name.as_ref().and_then(|name| res.get_color_space(name));
        let original = st.dict().get::<Object<'_>>(b"ColorSpace").or_else(|| st.dict().get::<Object<'_>>(b"CS"));
        let cs = space.as_ref().or(original.as_ref());
        self.out.incomplete_indexed_images |=
            crate::import_image::is_indexed(cs) && matches!(cs, Some(Object::Array(a)) if a.iter::<Object<'_>>().take(4).count() < 4);
        if name.is_some() {
            self.out
                .image_spaces
                .entry(image_key(st))
                .and_modify(|previous| {
                    if previous.as_ref().map(CacheKey::cache_key) != space.as_ref().map(CacheKey::cache_key) {
                        *previous = None;
                    }
                })
                .or_insert(space);
        }
        let transfer = self.state().transfer;
        self.out.has_transfer_images |= transfer;
        let default = res.get_color_space(&Name::new_unescaped(b"DefaultCMYK")).is_some();
        *self.out.cmyk_defaults.entry(id).or_default() |= default;
    }

    fn walk_form(&mut self, data: &[u8], res: &Resources<'p>, dict: &Dict<'_>, depth: u32) {
        let mut iter = TypedIter::new(data);
        self.note_fonts(res);
        // The interpreter saves the state for each content stream, and restores what the stream
        // left saved when it ends.
        let saves = self.saves();
        self.save();
        let mut mask = self.state().images.mask;
        self.enter_form_mask(dict, &mut mask);
        if self.states.len() > saves.0
            && let Some(state) = self.states.last_mut()
        {
            state.images.mask = mask;
            // A transparency group composites with the opacity and blend mode, and its own art
            // starts without them.
            if dict.get::<Dict<'_>>(b"Group").is_some() {
                (state.see_through, state.blended) = ([false; 2], false);
            }
        }
        // The interpreter has one path for a page and its forms: a form starts without one, and
        // what it leaves goes on after it.
        self.path = BuiltPath::default();
        let (mut clip, mut text_clip) = (false, TextClip::default());
        let own = self.saves();
        let floor = std::mem::replace(&mut self.stream_floor, own);
        self.walk_ops(&mut iter, res, depth, &mut clip, &mut text_clip);
        self.stream_floor = floor;
        self.out.cut |= !blank_tail(data.get(iter.committed()..).unwrap_or_default());
        self.end_stream(saves);
    }

    /// Scan the same stream windows as the interpreter without materializing the page.
    /// Graphics and optional-content state live across windows; page state is saved once.
    fn page(&mut self, page: &Page<'p>) {
        let resources = page.resources();
        self.note_fonts(resources);
        let saves = self.saves();
        self.save();
        self.stream_floor = self.saves();
        let mut content = page.content_reader();
        let mut window = Vec::new();
        let limit = max_window();
        let mut exhausted = false;
        let (mut clip, mut text_clip) = (false, TextClip::default());
        loop {
            let (committed, needs_more) = {
                let mut ops = TypedIter::new_window(&window, exhausted);
                self.walk_ops(&mut ops, resources, 0, &mut clip, &mut text_clip);
                (ops.committed(), ops.needs_more())
            };
            if committed > window.len() {
                self.out.cut = true;
                break;
            }
            window.drain(..committed);
            if self.out.cut {
                break;
            }
            if !needs_more || exhausted {
                // No success on an undecidable tail or on a parser stop before the source ends.
                // The typed iterator does not expose every malformed-operator failure.
                self.out.cut |= !exhausted || !blank_tail(&window);
                break;
            }
            if window.len() >= limit {
                self.out.cut = true;
                break;
            }
            let want = window.len().max(CONTENT_WINDOW).min(limit.saturating_sub(window.len()));
            if window.try_reserve(want).is_err() {
                self.out.cut = true;
                break;
            }
            if content.read_into(&mut window, want) == 0 {
                exhausted = true;
            }
        }
        self.out.cut |= content.truncated();
        self.end_stream(saves);
        self.close_frames(self.state().frames);
    }

    /// Follow a nonempty path's painted sides for layer routing, masks, and patterns.
    fn follow_path_paint(&mut self, sides: [bool; 2], res: &Resources<'p>) {
        if sides == [false; 2] {
            return;
        }
        self.reopen_drawn();
        if self.is_visible() {
            let images = self.state().images;
            self.paint_mask(images.mask);
            self.paint_patterns(&images, sides, res);
        }
    }

    /// Concatenate `matrix` to the current transformation matrix (`cm`, or a form's `/Matrix`).
    fn concat(&mut self, matrix: Affine) {
        self.ctm_lost |= self.unkept > 0 || self.states.len() >= MAX_INTERPRETER_SAVED_STATES;
        if let Some(state) = self.states.last_mut() {
            state.ctm *= matrix;
        }
    }

    /// Does the walk know which graphics state the interpreter draws with, past its limits too?
    fn follows_state(&self) -> bool {
        !self.ctm_lost && self.unkept == 0 && self.states.len() < MAX_INTERPRETER_SAVED_STATES
    }

    /// The path that just ended is a clip from now on, if `W` or `W*` made it one (`clips`; ISO
    /// 32000-1 §8.5.4). Followed as the interpreter keeps the box round what its clips leave: a
    /// form's `/BBox` isn't one of them.
    fn clip_to_path(&mut self, clips: bool) {
        let followed = self.follows_state();
        let extent = self.path.ended;
        let (true, Some(bounds), Some(state)) = (clips, extent.bounds, self.states.last_mut()) else { return };
        let [a, b, c, d, ..] = state.ctm.as_coeffs();
        let straight = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
        let clip = state.ctm.transform_rect_bbox(bounds);
        // The interpreter widens a clip with no width or no height, but not both, to a pixel.
        let flat = (bounds.width() == 0.0) != (bounds.height() == 0.0);
        if !followed || flat || !clip.is_finite() {
            state.clip_rough = true;
            return;
        }
        state.clip_rough |= !(extent.rect && straight);
        state.clip = Some(state.clip.map_or(clip, |before| before.intersect(clip)));
    }

    /// Count a text object that begins or ends with `op` ([`Self::text_object`]). Where one ends, its
    /// text may be a clip from now on (ISO 32000-1 §9.3.6), whose extent isn't followed.
    fn follow_text_object(&mut self, op: &TypedInstruction<'_, '_>, text_clip: &mut TextClip) {
        let ends = matches!(op, TypedInstruction::EndText(_));
        if !ends && !matches!(op, TypedInstruction::BeginText(_)) {
            return;
        }
        self.text_object = self.text_object.saturating_add(1);
        let clips = std::mem::take(&mut text_clip.shown) && ends;
        if let Some(state) = self.states.last_mut() {
            state.clip_rough |= clips;
        }
    }

    /// The clips set leave no area: the interpreter skips the forms drawn there.
    fn skips_forms(&self) -> bool {
        let clip = self.states.last().and_then(|s| s.clip);
        self.follows_state() && clip.is_some_and(|c| c.width() <= 0.0 || c.height() <= 0.0)
    }

    /// The interpreter is sure to draw a form here, if it isn't hidden: the clips set leave some of
    /// the page, and it is within its limits.
    fn draws_forms(&self) -> bool {
        let shows = |s: &State<'_>| !s.clip_rough && s.clip.is_none_or(|c| c.intersect(self.page_core).area() > 1e-6);
        self.follows_state() && self.forms < MAX_INTERPRETER_NESTED_PAINTS && self.states.last().is_some_and(shows)
    }

    fn walk_xobject(&mut self, s: &Stream<'p>, res: &Resources<'p>, depth: u32) {
        if !self.is_visible() {
            self.hidden_xobject(s, res, depth, self.state().images.text_mode);
            return;
        }
        let d = s.dict();
        if d.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Image") {
            if self.note_xobject_visibility(d, (true, true)) {
                self.walk_image(s, res);
            }
            return;
        }
        if d.get::<Name<'_>>(b"Subtype").as_deref() != Some(b"Form") || d.get::<[f32; 4]>(b"BBox").is_none() {
            return;
        }
        if self.skips_forms() || !self.note_xobject_visibility(d, (true, true)) {
            return;
        }
        if depth >= MAX_DEPTH {
            self.out.cut = true;
            return;
        }
        let Ok(data) = s.decoded() else {
            self.out.cut = true;
            return;
        };
        self.form_content = self.form_content.saturating_add(data.len());
        if self.form_content > MAX_FORM_CONTENT {
            self.out.cut = true;
            return;
        }
        // Ordinary filtered form decoders may return a prefix at their limit.
        // Reaching that bound cannot certify a complete form, even at an operator boundary.
        if !s.filters().is_empty() && data.len() >= self.max_form_bytes {
            self.out.cut = true;
            return;
        }
        // A form with no resources uses the resources of the enclosing scope.
        let own = d.contains_key(b"Resources").then(|| d.get::<Dict<'_>>(b"Resources").unwrap_or_default());
        let inner = Resources::from_scope(own, res.clone());
        let levels = self.begin_xobject(d);
        let doubted = usize::from(!self.draws_forms());
        self.forms += 1;
        self.save();
        self.concat(form_matrix(d));
        self.open_state_frame(d.contains_key(b"Group"));
        self.doubted_forms += doubted;
        self.walk_form(data.as_ref(), &inner, d, depth + 1);
        self.doubted_forms -= doubted;
        self.restore();
        if let Some(levels) = levels {
            self.end_xobject(levels);
        }
    }

    /// Follow the image `st`, which is drawn here.
    fn walk_image(&mut self, st: &Stream<'p>, res: &Resources<'p>) {
        let levels = self.begin_xobject(st.dict());
        self.reopen_drawn();
        self.paint_image_mask(st.dict(), self.state().images.mask);
        self.drawn_image(st, res);
        if let Some(levels) = levels {
            self.end_xobject(levels);
        }
    }

    /// Walk the operators of `iter`. `clip`: `W` or `W*` makes the path being built a clip once it is
    /// painted.
    fn walk_ops(&mut self, iter: &mut TypedIter<'_>, res: &Resources<'p>, depth: u32, clip: &mut bool, text_clip: &mut TextClip) {
        while let Some(op) = iter.next() {
            self.ops += 1;
            if self.ops > self.max_ops || self.out.tags.len() >= MAX_TAGS {
                self.out.cut = true;
                return;
            }
            let strokes = self.path.follow(&op, self.states.last().is_some_and(|s| s.round_caps));
            if let Some(sides) = path_paint(&op, &mut self.path.begun) {
                self.follow_path_paint(sides, res);
                let clips = std::mem::take(clip);
                self.clip_to_path(clips);
                // The interpreter sets no clip for an empty path.
                if clips && self.path.ended.bounds.is_some() {
                    self.open_state_frame(false);
                }
            }
            if let Some((stroke, selection)) = Self::pattern_selection(&op, res)
                && let Some(state) = self.states.last_mut()
            {
                let shading = Self::set_tiling(&mut state.images.tiling[usize::from(stroke)], selection, depth);
                let ink = shading.and_then(|dict| self.shading_ink(&dict.get::<Object<'_>>(b"Shading")?));
                self.set_pattern(stroke, ink);
            }
            self.follow_text_object(&op, text_clip);
            match op {
                TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                    let group = if let Some((dict, id)) = marked_content_oc(bdc.1, res) {
                        self.begin_tagged_content(&dict, id)
                    } else {
                        self.begin(true);
                        None
                    };
                    self.out.tags.push((Mark::Tag(tag_key(bdc.0.as_ref())), group));
                }
                TypedInstruction::BeginMarkedContent(bmc) => {
                    self.begin(true);
                    self.out.tags.push((Mark::Tag(tag_key(bmc.0.as_ref())), None));
                }
                TypedInstruction::EndMarkedContent(_) => self.end(),
                TypedInstruction::DashPattern(_) | TypedInstruction::ClipNonZero(_) | TypedInstruction::ClipEvenOdd(_) => {
                    if let Some(state) = self.states.last_mut() {
                        state.variable_storage = true;
                    }
                    if !matches!(op, TypedInstruction::DashPattern(_)) {
                        *clip = true;
                    }
                }
                TypedInstruction::TextRenderingMode(mode) => {
                    if let Some(state) = self.states.last_mut() {
                        state.images.text_mode = mode.0.as_i64();
                        state.variable_storage |= mode.0.as_f32() >= 4.0;
                    }
                }
                TypedInstruction::LineCap(cap) => self.set_round_caps(cap.0.as_i64() == 1),
                TypedInstruction::BeginText(_) => text_clip.begin(),
                TypedInstruction::EndText(_) if text_clip.end() => self.open_state_frame(false),
                TypedInstruction::Transform(t) => self.concat(cm_matrix(&t)),
                TypedInstruction::SaveState(_) => self.save(),
                TypedInstruction::RestoreState(_) => self.restore_in_stream(),
                TypedInstruction::SetGraphicsState(gs) => {
                    if let Some(d) = res.get_ext_g_state(gs.0) {
                        let mut selection = self.state().images;
                        self.graphics_state_images(&mut selection, gs.0, &d, res, depth);
                        let Some(s) = self.states.last_mut() else { continue };
                        s.images = selection;
                        let stroke = d.get::<bool>(b"OP");
                        s.stroke = stroke.unwrap_or(s.stroke);
                        // Without `/op`, `/OP` sets both.
                        s.fill = d.get::<bool>(b"op").or(stroke).unwrap_or(s.fill);
                        s.nonzero = d.get::<u8>(b"OPM").map_or(s.nonzero, |m| m != 0);
                        if let Some(on) = d.get::<bool>(b"TK") {
                            s.text_knockout = if on { TextKnockout::On } else { TextKnockout::Off };
                        }
                        for (see_through, key) in s.see_through.iter_mut().zip([b"ca", b"CA"]) {
                            *see_through = d.get::<f32>(key).map_or(*see_through, |alpha| alpha < 0.999);
                        }
                        if d.contains_key(b"BM") {
                            s.blended = blends(&d);
                        }
                        s.round_caps = d.get::<Number>(b"LC").map_or(s.round_caps, |cap| cap.as_i64() == 1);
                        s.variable_storage |= d.get::<Object<'_>>(b"D").is_some();
                        if let Some(transfer) = d.get::<Object<'_>>(b"TR2").or_else(|| d.get::<Object<'_>>(b"TR")) {
                            s.transfer = !matches!(transfer, Object::Name(_));
                            self.transfer_seen |= s.transfer;
                        }
                    }
                }
                TypedInstruction::TextFont(t) => {
                    let dict = res.get_font(t.0);
                    if let Some(font) = dict.as_ref().filter(|font| font.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Type3")) {
                        self.note_type3_keys(font);
                    }
                    let font = self.select_type3(dict, t.0, b" 1 Tf", res);
                    if let Some(state) = self.states.last_mut() {
                        state.images.font = font;
                    }
                }
                TypedInstruction::FillPathEvenOdd(_)
                | TypedInstruction::FillPathNonZero(_)
                | TypedInstruction::FillPathNonZeroCompatibility(_)
                | TypedInstruction::StrokePath(_)
                | TypedInstruction::CloseAndStrokePath(_)
                | TypedInstruction::FillAndStrokeEvenOdd(_)
                | TypedInstruction::FillAndStrokeNonZero(_)
                | TypedInstruction::CloseFillAndStrokeEvenOdd(_)
                | TypedInstruction::CloseFillAndStrokeNonZero(_) => {
                    let fills = !matches!(op, TypedInstruction::StrokePath(_) | TypedInstruction::CloseAndStrokePath(_));
                    self.path_drawn(fills, strokes);
                }
                // Drawn when the interpreter can read the shading (the page's count tells), as a
                // fill in a state of its own, in the shading's ink.
                TypedInstruction::Shading(s) => {
                    if let Some(sh) = res.get_shading(s.0) {
                        self.reopen_drawn();
                        if self.is_visible() {
                            self.paint_mask(self.state().images.mask);
                        }
                        let ink = self.shading_ink(&sh);
                        self.save();
                        self.set_pattern(false, ink);
                        let at = self.out.paints.len();
                        self.painted(false);
                        if self.out.paints.len() > at {
                            self.out.shadings.push(at);
                            self.out.doubt(at);
                        }
                        self.restore();
                    }
                }
                TypedInstruction::ColorSpaceNonStroke(cs) => {
                    let ink = self.space_ink(cs.0, res);
                    self.set_space(false, ink);
                }
                TypedInstruction::ColorSpaceStroke(cs) => {
                    let ink = self.space_ink(cs.0, res);
                    self.set_space(true, ink);
                }
                TypedInstruction::NonStrokeColorDeviceGray(_)
                | TypedInstruction::NonStrokeColorDeviceRgb(_)
                | TypedInstruction::NonStrokeColorCmyk(_) => {
                    self.set_space(false, None);
                }
                TypedInstruction::StrokeColorDeviceGray(_) | TypedInstruction::StrokeColorDeviceRgb(_) | TypedInstruction::StrokeColorCmyk(_) => {
                    self.set_space(true, None);
                }
                TypedInstruction::ShowText(_)
                | TypedInstruction::ShowTexts(_)
                | TypedInstruction::NextLineAndShowText(_)
                | TypedInstruction::ShowTextWithParameters(_) => self.shown(&op, res, depth, text_clip),
                TypedInstruction::InlineImage(i) if self.is_visible() && self.note_xobject_visibility(i.0.dict(), (true, true)) => {
                    self.walk_image(i.0, res);
                }
                TypedInstruction::InlineImage(i) => self.reopen_drawn_xobject(i.0.dict()),
                TypedInstruction::XObject(x) => {
                    let Some(s) = res.get_x_object(x.0) else { continue };
                    self.walk_xobject(&s, res, depth);
                    if self.out.cut {
                        return;
                    }
                }
                _ => {}
            }
        }
    }
}

/// The fonts of a document by cache key.
pub(crate) type FontNames = HashMap<u128, FontNote>;

/// What a document says of one of its fonts.
#[derive(Debug)]
pub(crate) struct FontNote {
    /// Its base (PostScript) font name.
    pub name: String,
    /// The file carries its glyphs ([`embeds_glyphs`]).
    pub embedded: bool,
    /// A composite font written vertically: its descendant's metrics.
    pub vertical: Option<Vertical>,
    /// Whether this is a Type 3 font.
    pub is_type3: bool,
    /// Whether this font specifies a /ToUnicode map.
    pub to_unicode: bool,
    /// Whether this Type 3 font contains coloured glyph descriptions (d0/ColorGlyph).
    pub is_colour: bool,
}

/// The most CIDs a vertical font's widths are read for (the most a CID-keyed font has).
const MAX_CIDS: u32 = 65_536;

/// A vertical composite font's metrics (ISO 32000-1 §9.7.4.3), in glyph space (1000 units an em):
/// where each glyph's position vector puts the column's centre.
#[derive(Debug, Default)]
pub(crate) struct Vertical {
    /// The default width (`DW`, w0).
    default: f64,
    /// Widths by CID (`W`).
    widths: HashMap<u32, f64>,
    /// The position vector's x by CID (`W2`'s vx).
    vx: HashMap<u32, f64>,
    /// The CID of each glyph: `None` when they can't be told (a CID-keyed CFF font's charset
    /// decides, or a font the file doesn't carry is drawn with a stand-in's glyphs).
    cids: Option<Cids>,
}

/// How glyph ids map back to CIDs.
#[derive(Debug)]
enum Cids {
    /// The same (`CIDToGIDMap` `/Identity`, or none).
    Identity,
    /// The first CID of each glyph a `CIDToGIDMap` stream maps.
    Map(HashMap<u32, u32>),
}

impl Vertical {
    /// How far right of glyph `gid`'s origin (glyph space) the column's centre is: the position
    /// vector's vx from `W2`, else half the glyph's width (w0 from `W`, or `DW`).
    pub fn centre(&self, gid: u32) -> f64 {
        let cid = match &self.cids {
            Some(Cids::Identity) => Some(gid),
            Some(Cids::Map(m)) => m.get(&gid).copied(),
            None => None,
        };
        let w0 = |cid: Option<u32>| cid.and_then(|c| self.widths.get(&c)).copied().unwrap_or(self.default) * 0.5;
        cid.and_then(|c| self.vx.get(&c)).copied().unwrap_or_else(|| w0(cid))
    }
}

/// The vertical metrics of font `f` when it is a composite font written vertically (its CMap's
/// writing mode is 1), from its descendant CIDFont. `embedded`: the file carries its glyphs.
pub(crate) fn vertical_metrics(f: &Dict<'_>, embedded: bool) -> Option<Vertical> {
    if f.get::<Name<'_>>(b"Subtype")?.as_ref() != b"Type0" {
        return None;
    }
    let vertical = match f.get::<Name<'_>>(b"Encoding") {
        Some(n) => n.as_ref().ends_with(b"-V"),
        None => f.get::<Stream<'_>>(b"Encoding").is_some_and(|s| s.dict().get::<i32>(b"WMode") == Some(1)),
    };
    if !vertical {
        return None;
    }
    let d = f.get::<Array<'_>>(b"DescendantFonts").and_then(|a| a.iter::<Dict<'_>>().next())?;
    let finite = |v: f64| v.is_finite() && v.abs() < 1e5;
    let default = d.get::<f64>(b"DW").filter(|w| finite(*w)).unwrap_or(1000.0);
    let mut widths = HashMap::new();
    if let Some(w) = d.get::<Array<'_>>(b"W") {
        cid_ranges(&w, 1, |cid, v| {
            if let [w0] = v {
                widths.insert(cid, *w0);
            }
        });
    }
    let mut vx = HashMap::new();
    if let Some(w2) = d.get::<Array<'_>>(b"W2") {
        cid_ranges(&w2, 3, |cid, v| {
            if let [_, x, _] = v {
                vx.insert(cid, *x);
            }
        });
    }
    widths.retain(|_, w| finite(*w));
    vx.retain(|_, x| finite(*x));
    let true_type = d.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"CIDFontType2");
    let cids = if !embedded || !true_type {
        None
    } else if let Some(s) = d.get::<Stream<'_>>(b"CIDToGIDMap") {
        // Two bytes a CID, the glyph it maps to.
        let data = s.decoded().ok()?;
        let mut m = HashMap::new();
        for (cid, g) in (0..MAX_CIDS).zip(data.as_chunks::<2>().0) {
            m.entry(u32::from(u16::from_be_bytes(*g))).or_insert(cid);
        }
        Some(Cids::Map(m))
    } else {
        Some(Cids::Identity)
    };
    Some(Vertical { default, widths, vx, cids })
}

/// Each CID a `W` or `W2` array (`per` numbers a CID) gives values for, and its values: `c [v…]`
/// gives CIDs from c on their values in turn, `c_first c_last v…` the same values to each of the
/// range. At most [`MAX_CIDS`] CIDs are read, and a list's values only as far as they take; `per`
/// is 1 or 3.
pub(crate) fn cid_ranges(a: &Array<'_>, per: usize, mut each: impl FnMut(u32, &[f64])) {
    let mut it = a.flex_iter();
    let mut read = 0;
    loop {
        if let Some((first, list)) = it.next::<(u32, Array<'_>)>() {
            // Read as they are given, no more than the CIDs read take.
            let mut values = list.iter::<f64>();
            let mut v = [0.0; 3];
            for cid in first..=u32::MAX {
                let Some(group) = v.get_mut(..per) else { return };
                if group.iter_mut().any(|slot| values.next().map(|x| *slot = x).is_none()) {
                    break;
                }
                read += 1;
                if read > MAX_CIDS {
                    return;
                }
                each(cid, group);
            }
        } else if per == 1
            && let Some((first, last, w)) = it.next::<(u32, u32, f64)>()
        {
            for cid in first..=last.min(first.saturating_add(MAX_CIDS)) {
                read += 1;
                if read > MAX_CIDS {
                    return;
                }
                each(cid, &[w]);
            }
        } else if per == 3
            && let Some((first, last, w, x, y)) = it.next::<(u32, u32, f64, f64, f64)>()
        {
            for cid in first..=last.min(first.saturating_add(MAX_CIDS)) {
                read += 1;
                if read > MAX_CIDS {
                    return;
                }
                each(cid, &[w, x, y]);
            }
        } else {
            return;
        }
    }
}

/// A font's PostScript name without its subset's six-letter tag (`ABCDEF+Name` is `Name`, ISO
/// 32000-1 §9.6.4).
pub(crate) fn without_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

/// The PostScript name of font `f`: its `BaseFont`. A composite (Type 0) font's `BaseFont` is its
/// CIDFont's name, a hyphen and its CMap's (`Name-Identity-H`, ISO 32000-1 §9.7.6.1), so its
/// descendant CIDFont's `BaseFont` is taken, the font program's own name (§9.7.4.1); without one,
/// the `BaseFont` without the CMap's name on its end.
pub(crate) fn font_name(f: &Dict<'_>) -> Option<String> {
    if f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3") {
        if let Some(base) = f.get::<Name<'_>>(b"BaseFont") {
            return Some(String::from_utf8_lossy(base.as_ref()).into_owned());
        }
        if let Some(name) = f.get::<Name<'_>>(b"Name") {
            return Some(String::from_utf8_lossy(name.as_ref()).into_owned());
        }
        return Some("Type3".to_string());
    }
    let base = String::from_utf8_lossy(f.get::<Name<'_>>(b"BaseFont")?.as_ref()).into_owned();
    if f.get::<Name<'_>>(b"Subtype").is_none_or(|s| s.as_ref() != b"Type0") {
        return Some(base);
    }
    let descendant = f.get::<Array<'_>>(b"DescendantFonts").and_then(|a| a.iter::<Dict<'_>>().next());
    if let Some(name) = descendant.and_then(|d| d.get::<Name<'_>>(b"BaseFont")).filter(|n| !n.as_ref().is_empty()) {
        return Some(String::from_utf8_lossy(name.as_ref()).into_owned());
    }
    let cmap = f.get::<Name<'_>>(b"Encoding").map(|n| String::from_utf8_lossy(n.as_ref()).into_owned());
    let stripped = cmap.and_then(|c| base.strip_suffix(c.as_str())?.strip_suffix('-').filter(|b| !b.is_empty()).map(str::to_string));
    Some(stripped.unwrap_or(base))
}

/// The procedure named by each explicit Encoding entry. ToUnicode describes extraction
/// and may give distinct procedures the same text.
fn type3_differences<'p>(font: &Dict<'p>) -> Option<HashMap<u8, Name<'p>>> {
    const MAX_DIFFERENCES: usize = 1024;
    let Some(differences) = font.get::<Dict<'_>>(b"Encoding").and_then(|enc| enc.get::<Array<'_>>(b"Differences")) else {
        return Some(HashMap::new());
    };
    let mut procedures = HashMap::new();
    let mut code = 0i64;
    for (index, item) in differences.iter::<Object<'_>>().enumerate() {
        if index == MAX_DIFFERENCES {
            return None;
        }
        match item {
            Object::Number(value) => code = value.as_i64(),
            Object::Name(name) => {
                if let Ok(code) = u8::try_from(code) {
                    procedures.insert(code, name);
                }
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    Some(procedures)
}

fn type3_base_encoding<'p>(font: &Dict<'p>) -> Option<Name<'p>> {
    let base = if let Some(encoding) = font.get::<Dict<'_>>(b"Encoding") {
        encoding.get::<Name<'_>>(b"BaseEncoding")
    } else {
        font.get::<Name<'_>>(b"Encoding")
    }?;
    matches!(base.as_ref(), b"StandardEncoding" | b"WinAnsiEncoding" | b"MacRomanEncoding" | b"MacExpertEncoding").then_some(base)
}

const MAX_NAME_BYTES: usize = 1024;

fn escape_name(out: &mut Vec<u8>, name: &[u8]) {
    const HEX: &[u8] = b"0123456789ABCDEF";
    for &byte in name {
        out.extend([b'#', HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
    }
}

fn font_selection(name: &Name<'_>, operator: &[u8]) -> Vec<u8> {
    if name.as_ref().len() > MAX_NAME_BYTES {
        return Vec::new();
    }
    let mut select = b"BT /".to_vec();
    escape_name(&mut select, name.as_ref());
    select.extend(operator);
    select
}

/// The most bytes of a Type 3 font's glyph procedures decoded to look for colored glyphs.
const MAX_CHARPROC_BYTES: usize = 16 << 20;

// The glyph procedures decoded by `sets_glyph_colors` on this thread.
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_CHARPROC_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether Type 3 font `f` has a glyph procedure that sets its own color (`d0`, ISO 32000-1
/// §9.6.5): its procedures are read until one starts with `d0`, each up to its `d0` or `d1`. Past
/// [`MAX_CHARPROC_BYTES`] of them the font is taken to have one.
fn sets_glyph_colors(f: &Dict<'_>) -> bool {
    let Some(char_procs) = f.get::<Dict<'_>>(b"CharProcs") else { return false };
    let mut seen_streams = HashSet::new();
    let mut decoded_bytes = 0usize;
    for key in char_procs.keys() {
        if let Some(stream) = char_procs.get::<Stream<'_>>(key.as_ref()) {
            if !seen_streams.insert(stream.cache_key()) {
                continue;
            }
            if decoded_bytes >= MAX_CHARPROC_BYTES {
                return true;
            }
            #[cfg(test)]
            TEST_CHARPROC_DECODES.with(|n| n.set(n.get() + 1));
            if let Ok(data) = stream.decoded_within(MAX_CHARPROC_BYTES.saturating_sub(decoded_bytes)) {
                decoded_bytes = decoded_bytes.saturating_add(data.len());
                let mut iter = TypedIter::new(data.as_ref());
                while let Some(op) = iter.next() {
                    match op {
                        TypedInstruction::ColorGlyph(_) => return true,
                        TypedInstruction::ShapeGlyph(_) => break,
                        _ => {}
                    }
                }
            }
        }
    }
    false
}

/// Whether font `f` carries its own glyphs: a font program in its descriptor (a composite font's in
/// its descendant's), or a Type 3 font's glyph procedures. A font that doesn't is drawn with a
/// stand-in, whose glyphs say nothing about which installed face the document means.
fn embeds_glyphs(f: &Dict<'_>) -> bool {
    if f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3") {
        return true;
    }
    // A font program is a stream, so always an indirect object.
    let program = |d: &Dict<'_>| {
        d.get::<Dict<'_>>(b"FontDescriptor").is_some_and(|fd| [&b"FontFile"[..], b"FontFile2", b"FontFile3"].iter().any(|k| fd.get_ref(*k).is_some()))
    };
    program(f) || f.get::<Array<'_>>(b"DescendantFonts").and_then(|a| a.iter::<Dict<'_>>().next()).is_some_and(|d| program(&d))
}

/// Walk `page` as the interpreter will: `all_on` when [`all_on`] turned every group on. Fonts
/// found are noted in `fonts` (their cache key → base font name, and whether the file carries its
/// glyphs).
pub(crate) fn scan_page<'p>(
    page: &Page<'p>,
    ocgs: &mut Ocgs,
    all_on: bool,
    fonts: &mut FontNames,
    max_form_bytes: usize,
) -> Result<Scan<'p>, PdfError> {
    let walked = walk_page(page, ocgs, all_on, false, fonts, max_form_bytes);
    #[cfg(any(test, feature = "read-count"))]
    FORM_CONTENT_WALKED.with(|n| n.set(n.get().saturating_add(walked.form_content)));
    let scan = walked.out;
    if scan.cut { Err(incomplete_content()) } else { Ok(scan) }
}

#[cfg(any(test, feature = "read-count"))]
thread_local! {
    /// The bytes of form content [`scan_page`] walked on this thread (tests).
    pub(crate) static FORM_CONTENT_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of form content a page's scan walks before it refuses the page (tests).
#[cfg(any(test, feature = "read-count"))]
pub fn form_content_limit() -> usize {
    MAX_FORM_CONTENT
}

/// Walk `page` as the interpreter will (`all_on` as for [`scan_page`]). `check_reopen`: also follow
/// the art an all-on copy would draw where the file hides it ([`reopen_changes_visibility`]).
pub(crate) fn walk_page<'w, 'p>(
    page: &Page<'p>,
    ocgs: &'w mut Ocgs,
    all_on: bool,
    check_reopen: bool,
    fonts: &'w mut FontNames,
    max_form_bytes: usize,
) -> Walker<'w, 'p> {
    let off = if all_on { HashSet::new() } else { ocgs.off.clone() };
    let mut w = Walker {
        ocgs,
        off,
        all_on,
        xref: page.xref(),
        fonts,
        font_dicts: HashSet::new(),
        visible: vec![],
        reopen: vec![],
        seen: vec![],
        layers: vec![],
        hidden_ops: 0,
        hidden_content: 0,
        check_reopen,
        frames: Vec::new(),
        ops: 0,
        max_ops: max_ops(),
        max_form_bytes,
        form_content: 0,
        #[cfg(not(test))]
        max_nested_content: MAX_FORM_CONTENT,
        #[cfg(test)]
        max_nested_content: TEST_MAX_NESTED_CONTENT.get(),
        nested_content: 0,
        nested_ops: 0,
        nested_image_notes: 0,
        nested_image_reads: HashMap::new(),
        selected_fonts: HashMap::new(),
        type3_base_names: 0,
        mask_indices: HashMap::new(),
        masks: Vec::new(),
        out: Scan::default(),
        reopen_unsafe: false,
        states: vec![State::default()],
        unkept: 0,
        ctm_lost: false,
        transfer_seen: false,
        transfer_restore_uncertain: false,
        text: TextOverprint::None,
        see_through_text: None,
        painted_text: None,
        page_see_through_text: None,
        page_painted_text: None,
        see_through_text_cut: false,
        doubted_forms: 0,
        forms: 0,
        page_core: [crate::CropTo::Media, crate::CropTo::Crop, crate::CropTo::Bleed, crate::CropTo::Trim, crate::CropTo::Art]
            .map(|which| crate::pages::page_box(page, which))
            .into_iter()
            .reduce(|a, b| a.intersect(b))
            .unwrap_or_default(),
        text_object: 0,
        path: BuiltPath::default(),
        stream_floor: (0, 0),
        text_inks: [RunInk::None; 2],
        ink_index: HashMap::new(),
        inks_cut: false,
    };
    w.page(page);
    w.out.has_transfer_images |= w.transfer_seen && w.transfer_restore_uncertain;
    w.inks_cut |= !w.out.text_inks.set(w.out.paints.len(), w.text_inks.map(RunInk::ink));
    if w.inks_cut {
        w.out.inks.clear();
    }
    w.out.texts.push(w.text);
    w.end_text_run(w.out.paints.len());
    if let (Some((text, _)), Some((_, with_opaque, filled))) = (w.page_see_through_text, w.page_painted_text) {
        w.out.page_see_through_text = SeeThroughText { with_opaque, filled, ..text };
    }
    w
}

/// Would reopening change visibility that the builder cannot retain through layer routing?
pub(crate) fn reopen_changes_visibility(page: &Page<'_>, ocgs: &mut Ocgs, max_form_bytes: usize) -> Result<bool, PdfError> {
    let mut fonts = HashMap::new();
    let walk = walk_page(page, ocgs, false, true, &mut fonts, max_form_bytes);
    if walk.out.cut { Err(incomplete_content()) } else { Ok(walk.reopen_unsafe) }
}

/// `bytes` with an update appended that drops the catalog's `/OCProperties`, so every group
/// draws; `None` when the file's structure can't take one.
pub(crate) fn all_on(bytes: &[u8], pdf: &Pdf) -> Option<Vec<u8>> {
    let root = pdf.xref().root_id();
    let catalog = pdf.xref().get::<Dict<'_>>(root)?;
    let body = catalog.data().strip_suffix(b">>")?;
    let prev = last_xref(bytes)?;
    let trailer = trailer_at(bytes, prev)?;
    let inner = trailer.strip_prefix(b"<<")?.strip_suffix(b">>")?;
    let mut out = bytes.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let at = out.len();
    out.extend(format!("{} {} obj\n", root.obj_number, root.gen_number).bytes());
    out.extend_from_slice(body);
    // A later key wins: the groups' configuration is gone, so the interpreter draws them all.
    out.extend_from_slice(b" /OCProperties null >>\nendobj\n");
    let xref = out.len();
    out.extend(format!("xref\n{} 1\n{at:010} {:05} n \ntrailer\n<<", root.obj_number, root.gen_number).bytes());
    out.extend_from_slice(inner);
    out.extend(format!(" /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n").bytes());
    Some(out)
}

/// The offset the file's last `startxref` points to.
fn last_xref(bytes: &[u8]) -> Option<usize> {
    let at = bytes.windows(9).rposition(|w| w == b"startxref")?;
    let rest = bytes.get(at + 9..)?;
    let digits: String = rest.iter().skip_while(|c| c.is_ascii_whitespace()).take_while(|c| c.is_ascii_digit()).map(|&c| c as char).collect();
    digits.parse().ok().filter(|&p: &usize| p < bytes.len())
}

/// The trailer dictionary of the cross-reference section at `at` (a table's `trailer`, or a
/// cross-reference stream's dictionary), as written.
fn trailer_at(bytes: &[u8], at: usize) -> Option<&[u8]> {
    let rest = bytes.get(at..)?;
    let from = if rest.trim_ascii_start().starts_with(b"xref") { rest.windows(7).position(|w| w == b"trailer")? } else { 0 };
    let open = from + rest.get(from..)?.windows(2).position(|w| w == b"<<")?;
    let d = Dict::from_bytes(rest.get(open..)?)?;
    Some(d.data())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page that paints `paths` paths, those `doubtful` in doubt, with see-through text in a text
    /// object of its own before each and after the last, its text knockout off where `off`.
    fn page(paths: usize, doubtful: impl Fn(usize) -> bool, off: impl Fn(usize) -> bool) -> Scan<'static> {
        let mut scan = Scan {
            paints: vec![false; paths],
            texts: vec![TextOverprint::All { fill: false, stroke: false }; paths + 1],
            page_see_through_text: SeeThroughText { knockout: TextKnockout::Mixed, ..Default::default() },
            ..Default::default()
        };
        (0..paths).filter(|&k| doubtful(k)).for_each(|k| scan.doubt(k));
        let run = |k| {
            let knockout = if off(k) { TextKnockout::Off } else { TextKnockout::On };
            SeeThroughRun { before: k, text: SeeThroughText { knockout, one_object: true, with_opaque: true, ..Default::default() }, object: k }
        };
        scan.see_through_text = (0..=paths).map(run).collect();
        scan
    }

    /// The see-through text before each path drawn is told as what holds for it whichever of the
    /// paths in doubt are left out, for each number of them, on every page of four paths.
    #[test]
    fn see_through_text_is_told_as_what_holds_whichever_paths_are_left_out() {
        const PATHS: usize = 4;
        let set = |bits: u32, k: usize| (bits >> k) & 1 == 1;
        let mut told = 0;
        for doubtful in 0..1u32 << PATHS {
            for off in 0..1u32 << (PATHS + 1) {
                for missing in 0..=doubtful.count_ones() {
                    let mut scan = page(PATHS, |k| set(doubtful, k), |k| set(off, k));
                    let drawn = PATHS - missing as usize;
                    scan.match_see_through_text(Some(drawn));
                    for k in 0..=drawn {
                        let mut holds: Option<(TextKnockout, bool)> = None;
                        for left_out in (0..1u32 << PATHS).filter(|l| l & !doubtful == 0 && l.count_ones() == missing) {
                            // The text the interpreter shows before its `k`-th path.
                            let shown: Vec<usize> = (0..=PATHS).filter(|&j| (0..j).filter(|&i| !set(left_out, i)).count() == k).collect();
                            for &j in &shown {
                                let knockout = if set(off, j) { TextKnockout::Off } else { TextKnockout::On };
                                let alone = shown.len() == 1;
                                holds = Some(holds.map_or((knockout, alone), |(before, one)| {
                                    (if before == knockout { before } else { TextKnockout::Mixed }, one && alone)
                                }));
                            }
                        }
                        let text = scan.see_through_text(k);
                        assert_eq!(Some((text.knockout, text.one_object)), holds, "{doubtful:04b} {off:05b}: {missing} left out, before {k}");
                        told += 1;
                    }
                }
            }
        }
        // 2^5 choices of knockout, for each choice of paths in doubt and number of them left out:
        // the sum over d in doubt of C(4, d) times the 5 + 4 + … places text is shown at.
        assert_eq!(told, 32 * (5 + 4 * 9 + 6 * 12 + 4 * 14 + 15));
    }

    /// Text that may be before more of the walk's paths than are compared is told as all of the
    /// page's, and so is all of it when the paths in doubt don't account for those not drawn.
    #[test]
    fn see_through_text_that_can_be_before_too_many_paths_is_told_as_the_pages() {
        let whole = |missing: usize| {
            // A hundred paths in doubt, a hundred that aren't, and a hundred in doubt.
            let mut scan = page(300, |k| !(100..200).contains(&k), |_| true);
            scan.match_see_through_text(Some(300 - missing));
            scan
        };
        let within = MAX_RUNS_COMPARED - 1;
        // The text before the 100th path drawn is before that of the walk or of the next `missing`.
        assert_eq!(whole(within).see_through_text(100).knockout, TextKnockout::Off);
        assert_eq!(whole(within + 1).see_through_text(100).knockout, TextKnockout::Mixed);
        assert_eq!(whole(200).see_through_text(0).knockout, TextKnockout::Mixed, "all of 101 paths in doubt");
        assert_eq!(whole(201).see_through_text(100).knockout, TextKnockout::Mixed, "more than are in doubt");
        let mut scan = page(3, |_| true, |_| true);
        scan.match_see_through_text(None);
        assert_eq!(scan.see_through_text(0).knockout, TextKnockout::Mixed, "not counted");
    }
}
