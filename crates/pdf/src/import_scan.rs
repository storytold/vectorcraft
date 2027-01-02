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

use std::borrow::Cow;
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
use vectorcraft_doc::source::{Chunks, Room};

use crate::PdfError;
use crate::import_color::ink_names;

/// The interpreter's limit on nested form XObjects.
pub(crate) const MAX_DEPTH: u32 = 50;

/// The most graphics states saved at once (PDF's own limit for nesting is 28; files nest far deeper).
pub(crate) const MAX_STATES: usize = 65_536;
/// The interpreter's limit on saved graphics states.
const MAX_INTERPRETER_SAVED_STATES: usize = 4_096;
/// The interpreter's limit on the bytes of saved graphics states.
const MAX_INTERPRETER_SAVED_BYTES: usize = 64 << 20;
/// More bytes than a saved graphics state has without its clips, and more than each clip adds.
const MOST_STATE_BYTES: usize = 12 << 10;
const CLIP_BYTES: usize = 8;
/// About the memory that what the walk notes of one operator takes, in bytes.
const OP_MEMORY: u64 = 32;
/// The memory that a marked-content sequence noted takes, and a change of ink.
const TAG_MEMORY: u64 = size_of::<(Mark, Option<usize>)>() as u64;
const INK_MEMORY: u64 = 24;
/// The most content operators walked per page for each chunk of the file ([`Chunks::of_art`]), as
/// [`MAX_FORM_CONTENT`], [`MAX_TAGS`] and [`MAX_INK_CHANGES`] are (a guard against forms drawn within each other
/// many times over): the art past it can't be told apart by group. A drawing of a million paths
/// takes a few million; the walk reads about 15 million a second, twice as fast as the
/// interpreter draws them. A page with more content than this many bytes raises it for that
/// content ([`page_ops_limit`]).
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
            // Art marked with a membership dictionary can print where the group of its layer doesn't.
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

    /// Note the group or the groups named in the membership dictionary `d`, up to [`MAX_GROUPS`].
    /// Return the group's index, or the first member's index if it is available.
    /// An inline membership dictionary has no `id`.
    fn group_of(&mut self, d: &Dict<'_>, id: Option<ObjectIdentifier>, xref: &craft::pdf::syntax::xref::XRef) -> Option<usize> {
        let Some(id) = id.filter(|_| !is_membership(d, id)) else {
            let array = d.get::<Array<'_>>(b"OCGs");
            let mut members = array.iter().flat_map(|a| a.raw_iter()).filter_map(|i| i.as_obj_ref()).take(MAX_GROUPS);
            let id = ObjectIdentifier::from(members.next().or_else(|| d.get_ref(b"OCGs"))?);
            let first = self.index.get(&id).copied().or_else(|| {
                if self.full() {
                    return None;
                }
                Some(self.add(id, &xref.get::<Dict<'_>>(id)?, false))
            });
            while !self.full() {
                let Some(id) = members.next().map(ObjectIdentifier::from) else { break };
                if !self.index.contains_key(&id)
                    && let Some(dict) = xref.get::<Dict<'_>>(id)
                {
                    self.add(id, &dict, false);
                }
            }
            return first;
        };
        self.note(id, d)
    }

    /// The index of group `id` if it is noted and on.
    fn noted_on(&self, id: ObjectIdentifier) -> Option<usize> {
        let g = *self.index.get(&id)?;
        self.is_on(g).then_some(g)
    }

    fn is_on(&self, g: usize) -> bool {
        self.list.get(g).is_some_and(|group| group.on)
    }

    /// Reports the visibility of the layer that hidden content is routed to, without recording new groups.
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

    /// Returns the IDs added from `start` onward in list order.
    pub(crate) fn added_ids(&self, start: usize) -> Vec<ObjectIdentifier> {
        if start >= self.list.len() {
            return Vec::new();
        }
        let mut added: Vec<_> = self.index.iter().filter_map(|(&id, &index)| (index >= start).then_some((index, id))).collect();
        added.sort_unstable_by_key(|&(index, _)| index);
        added.into_iter().map(|(_, id)| id).collect()
    }

    /// Notes groups from `pdf` in the given order.
    pub(crate) fn note_ids(&mut self, pdf: &Pdf, ids: &[ObjectIdentifier]) {
        let xref = pdf.xref();
        for &id in ids {
            let dict = xref.get::<Dict<'_>>(id).unwrap_or_default();
            self.note(id, &dict);
        }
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

    /// Whether an object of the file marked with the group or membership dictionary `d` (`id`) shows
    /// when the file opens.
    pub(crate) fn shows(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>) -> bool {
        let on = |id: &ObjectIdentifier| !self.off.contains(id) && self.index.get(id).is_none_or(|&g| self.is_on(g));
        self.marked_on(d, id, &on, true)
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
                self.catalog_ids.contains(&id).then(|| on(&id))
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

/// Art that images are drawn in, with resources of its own: a tiling cell or a soft mask.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NestedArt {
    Cell(u128),
    Mask(ObjectIdentifier),
}

/// The images that one reading of a cell, a soft mask or a glyph came to, by what they name as their color
/// space. One image can recur in more than one form in the art.
#[derive(Default)]
struct ScopedImageSpaces {
    /// The reading left out some of the art, or an image in it.
    cut: bool,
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

#[derive(Clone, Default)]
struct TilingPaint<'p> {
    stream: Option<Rc<Stream<'p>>>,
    depth: u32,
    external: bool,
}

impl TilingPaint<'_> {
    /// Whether no tiling pattern is selected, neither one of the file nor one with external data.
    fn is_empty(&self) -> bool {
        self.stream.is_none() && !self.external
    }
}

/// The clips set in a pattern cell, a soft mask or a glyph, as far as they tell whether the interpreter
/// draws forms there.
#[derive(Clone, Copy, Default)]
struct NestedClip {
    /// Maps user space to that of the cell, mask or glyph.
    ctm: Affine,
    /// The box round what the clips leave. `None`: none is set.
    bounds: Option<Rect>,
    /// How many states are saved, those round the open forms and the open content streams included.
    saves: usize,
    /// How many clips are set, the boxes of those forms included.
    clips: usize,
    /// The state may hold dashes or a text clip, whose size isn't followed.
    unmeasured: bool,
}

impl NestedClip {
    /// The content stream of a pattern cell or a glyph begins. The interpreter saves the state there.
    fn in_stream() -> Self {
        Self { saves: 1, ..Self::default() }
    }

    /// The state is saved. `false`: the interpreter may skip that.
    fn save(&mut self) -> bool {
        self.saves += 1;
        !self.unmeasured && !may_skip_save(self.saves, self.clips)
    }

    /// A form with `matrix` is drawn. The interpreter saves the state for the form and again for its content
    /// stream, which begins in the box of the form. `false`: as for [`Self::save`].
    fn enter_form(&mut self, matrix: Affine) -> bool {
        let form = self.save();
        self.ctm *= matrix;
        self.clips += 1;
        let stream = self.save();
        form && stream
    }
}

/// May the interpreter skip a save that makes the number of saved states `saves`, with up to `clips` clips in
/// each? What is set after such a save then stays set after its `Q`.
fn may_skip_save(saves: usize, clips: usize) -> bool {
    let bytes = MOST_STATE_BYTES.saturating_add(clips.saturating_mul(CLIP_BYTES)).saturating_mul(saves);
    saves >= MAX_INTERPRETER_SAVED_STATES || bytes > MAX_INTERPRETER_SAVED_BYTES
}

/// The path that a pattern cell, a soft mask or a glyph builds.
#[derive(Default)]
struct NestedPath {
    built: BuiltPath,
    /// `W` or `W*` makes it a clip when it ends.
    clips: bool,
}

impl NestedPath {
    /// Follow `op`, which may change the matrix or the clips of `clip`: the sides it paints of the path.
    fn follow(&mut self, op: &TypedInstruction<'_, '_>, clip: &mut NestedClip) -> [bool; 2] {
        self.built.follow(op, false);
        match op {
            TypedInstruction::Transform(t) => clip.ctm *= cm_matrix(t),
            TypedInstruction::ClipNonZero(_) | TypedInstruction::ClipEvenOdd(_) => {
                self.clips = true;
                clip.clips += 1;
            }
            TypedInstruction::DashPattern(_) => clip.unmeasured = true,
            TypedInstruction::TextRenderingMode(mode) => clip.unmeasured |= mode.0.as_f32() >= 4.0,
            _ => {}
        }
        let Some(sides) = path_paint(op, &mut self.built.begun) else { return [false; 2] };
        if std::mem::take(&mut self.clips)
            && let Some(path) = self.built.ended
        {
            clip.bounds = clipped_by(clip.bounds, clip.ctm, path);
        }
        sides
    }
}

/// The box round what the clip `before` leaves, once a path in `bounds` under `ctm` is a clip too. The
/// interpreter widens a clip with no width or no height, but not both, to a pixel: such a path changes
/// nothing here, as one that isn't finite does not.
fn clipped_by(before: Option<Rect>, ctm: Affine, bounds: Rect) -> Option<Rect> {
    let clip = ctm.transform_rect_bbox(bounds);
    let flat = (bounds.width() == 0.0) != (bounds.height() == 0.0);
    if flat || !clip.is_finite() {
        return before;
    }
    Some(before.map_or(clip, |before| before.intersect(clip)))
}

/// Does the box `clip` have no area?
fn is_without_area(clip: Rect) -> bool {
    clip.width() <= 0.0 || clip.height() <= 0.0
}

#[derive(Clone, Default)]
struct ImageState<'p> {
    clip: NestedClip,
    font: Option<u128>,
    mask: Option<MaskSelection>,
    text_mode: i64,
    tiling: [TilingPaint<'p>; 2],
}

impl ImageState<'_> {
    /// The state at the start of the content stream of a pattern cell or a glyph ([`NestedClip::in_stream`]).
    fn in_stream() -> Self {
        Self { clip: NestedClip::in_stream(), ..Self::default() }
    }
}

#[derive(Clone, Copy)]
enum MaskSelection {
    Tracked {
        index: usize,
        depth: u32,
    },
    External,
    /// A mask past the number that the walk follows.
    Untracked(ObjectIdentifier),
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
    pub form_content: usize,
    /// Each marked-content sequence, and each form and image drawn with a group of its own, in order:
    /// its mark and the layer (index into [`Ocgs::list`]) its art goes to. `None`: the layer of the
    /// art round it.
    pub tags: Vec<(Mark, Option<usize>)>,
    /// The indices in [`Self::tags`] of the optional content that holds the form of a layer this app
    /// wrote, with no clip before the form.
    pub layer_forms: HashSet<usize>,
    /// The groups of [`Self::tags`] on hidden layers, in a file read with them off: none of their
    /// art is drawn.
    pub undrawn: HashSet<usize>,
    /// The groups of [`Self::tags`] on hidden layers, whether their art is drawn or not.
    pub hidden: HashSet<usize>,
    /// The groups of [`Self::hidden`], and those on layers that don't print.
    pub withheld: HashSet<usize>,
    /// Content was incomplete or a scan limit was reached (the first reason found). No document
    /// may be returned from this scan, since its routing no longer describes every object the
    /// interpreter draws.
    pub cut: Option<Cut>,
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
    /// The cells and soft masks that the walk came to, each with whether all readings of it were whole.
    whole_nested_art: HashMap<NestedArt, bool>,
    /// The walk left out some art of cells, soft masks or glyphs, or an image in it.
    nested_images_cut: bool,
    /// An Indexed color space is incomplete, possibly preventing any image callback.
    pub incomplete_indexed_images: bool,
    /// Imported artwork uses a stream whose data is in another file.
    pub external_data: bool,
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
    /// The Type 3 fonts the page's content selects, by their cache key: content that begins text
    /// and selects the font, the resources it is named in, and how many glyphs it has.
    pub type3_selections: HashMap<u128, (Vec<u8>, Resources<'p>, usize)>,
}

impl Scan<'_> {
    /// The warning for the image `key`, which names its color space, where a cell, a soft mask or a glyph
    /// (`scope`) draws it. `None`: its space there mixes no inks, or the walk did not come to it
    /// ([`Self::missed_nested_image`]).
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

    /// Whether the walk, at one of its limits, can have left out an image that a cell, a soft mask or a glyph
    /// (`scope`) draws, so that its color space there is not known. That is any image of a cell or a mask that
    /// the walk did not read whole, and of any glyph once it left out some art.
    pub(crate) fn missed_nested_image(&self, scope: Option<ImageScope>) -> bool {
        let art = scope.and_then(|scope| match scope {
            ImageScope::Pattern(pattern) => Some(NestedArt::Cell(pattern)),
            ImageScope::Mask(mask) => Some(NestedArt::Mask(mask)),
            ImageScope::Type3(_) => None,
        });
        self.nested_images_cut && art.is_none_or(|art| self.whole_nested_art.get(&art) != Some(&true))
    }

    /// Notes a reading of `art`, which was `whole` or left out some of it.
    fn note_nested_reading(&mut self, art: NestedArt, whole: bool) {
        self.whole_nested_art.entry(art).and_modify(|all| *all &= whole).or_insert(whole);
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

/// Warning: an image that mixes spot inks with other colorants lost them where it is drawn.
pub(crate) const MIXED_NESTED_IMAGE: &str = "mixed DeviceN images with unsupported graphics state use their alternate appearance";

/// Warning: an image names a color space of the resources that is not known, or that differs between them.
pub(crate) const UNRESOLVED_IMAGE_SPACE: &str = "an image has an unresolved or conflicting resource color space; its inks could not be preserved";

fn nested_image_note(mixed: bool, other: bool) -> Option<&'static str> {
    match (mixed, other) {
        (true, true) => Some("an image has conflicting nested resource color spaces; its inks could not be preserved"),
        (true, false) => Some(MIXED_NESTED_IMAGE),
        (false, _) => None,
    }
}

impl Scan<'_> {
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
    /// changes there and `most` changes are kept already, so this one isn't kept.
    fn set(&mut self, at: usize, v: T, most: usize) -> bool {
        if self.0.last().map_or(T::default(), |(_, last)| *last) == v {
            return true;
        }
        if self.0.len() >= most {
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

/// How the graphics state composites a transparency group drawn in it (ISO 32000-1, 11.6.6). What can't
/// be told counts as set.
#[derive(Clone, Copy, Default)]
struct Compositing {
    /// The nonstroking alpha is less than opaque.
    see_through: bool,
    /// The blend mode isn't Normal.
    blends: bool,
    /// There is a soft mask.
    masked: bool,
}

impl Compositing {
    const UNKNOWN: Self = Self { see_through: true, blends: true, masked: true };

    /// The graphics state parameter dictionary `state` is set. It keeps what it has no entry for.
    fn set(&mut self, state: &Dict<'_>) {
        self.see_through = state.get::<f32>(b"ca").map_or(self.see_through, |alpha| alpha < 0.999);
        if state.contains_key(b"BM") {
            self.blends = sets_a_blend_mode(state);
        }
        if state.contains_key(b"SMask") {
            // The interpreter reads no name but `None`.
            let name = state.get::<Name<'_>>(b"SMask");
            self.masked = name.map_or_else(|| state.get::<Dict<'_>>(b"SMask").is_some(), |name| self.masked && name.as_ref() != b"None");
        }
    }

    /// When the builder can keep the art of `form`, drawn in this state, as one group on one layer: for a
    /// transparency group that isolates, knocks out, or is composited as a whole. The art of any other
    /// form goes to its own layers.
    fn keeps_group(self, form: &Dict<'_>) -> Keeps {
        let Some(group) = form.get::<Dict<'_>>(b"Group") else { return Keeps::Loose };
        let isolates = group.get::<bool>(b"I") == Some(true);
        if isolates || self.see_through || self.blends || self.masked {
            Keeps::Whole
        } else if group.get::<bool>(b"K") == Some(true) {
            Keeps::Elements
        } else {
            Keeps::Plain
        }
    }

    /// The state that the content of `form` starts in. That of a transparency group starts opaque, in Normal
    /// and unmasked (ISO 32000-1, 11.6.6).
    fn inside(self, form: &Dict<'_>) -> Self {
        if form.get::<Dict<'_>>(b"Group").is_some() { Self::default() } else { self }
    }
}

/// The blend modes other than Normal (ISO 32000-1, Tables 136 and 137).
const BLEND_MODES: [&[u8]; 15] = [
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

/// The most names read of an array of blend modes.
const MAX_LISTED_MODES: usize = 64;

/// Does the `/BM` of the graphics state parameter dictionary `state` set another blend mode than Normal?
/// An array gives the first mode that is known, and what has none gives Normal (ISO 32000-1, Table 58).
/// More names than are read count as another mode.
fn sets_a_blend_mode(state: &Dict<'_>) -> bool {
    let blends = |name: &Name<'_>| BLEND_MODES.contains(&name.as_ref());
    if let Some(name) = state.get::<Name<'_>>(b"BM") {
        return blends(&name);
    }
    let Some(modes) = state.get::<Array<'_>>(b"BM") else { return false };
    let mut read = 0;
    for name in modes.iter::<Name<'_>>().take(MAX_LISTED_MODES) {
        if blends(&name) || name.as_ref() == b"Normal" {
            return blends(&name);
        }
        read += 1;
    }
    read == MAX_LISTED_MODES
}

/// The state that a form drawn in hidden content is read in.
#[derive(Clone, Copy)]
struct HiddenState {
    /// The text rendering mode.
    text_mode: i64,
    /// Whether hidden content selected a font whose glyphs are outlines, not a Type 3 font. False for
    /// a font that was selected outside of it.
    outline_font: bool,
    compositing: Compositing,
    /// How many states are saved round the form.
    saves: usize,
}

/// This tracks overprint parameters (ISO 32000-1 §8.6.7; `OP`, `op` and `OPM` in Table 58),
/// fill and stroke inks, and transfer functions for images.
#[derive(Clone, Default)]
struct State<'p> {
    stroke: bool,
    fill: bool,
    /// Overprint mode 1 (nonzero overprint).
    nonzero: bool,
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
    images: ImageState<'p>,
    compositing: Compositing,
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

/// When the builder keeps the art of a clip or form as one group on one layer.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Keeps {
    /// Never: a clip, or a form that is no transparency group. Its art is that of the group round it.
    #[default]
    Loose,
    /// Never: a transparency group that shows as its art does without it. It is one element of a knockout
    /// group round it.
    Plain,
    /// A knockout group: unless one group that is not kept is all its art, which leaves nothing to knock out.
    Elements,
    /// Always: a transparency group that isolates or is composited as a whole.
    Whole,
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
    /// When the builder keeps the form as one group on one layer ([`Compositing::keeps_group`]).
    keeps: Keeps,
    /// It has an object in no transparency group in it, or a transparency group that is kept.
    loose: bool,
    /// How many transparency groups that are not kept it has, not those in one another.
    plain_groups: usize,
    /// How many clips and forms with objects are nested in it.
    depth: usize,
    /// It has a clip, or a form that is no transparency group, with nothing in it.
    empty_clip: bool,
}

impl ReopenFrame {
    /// Is the art kept as one group on one layer? The builder doesn't cut clips nested deeper than
    /// [`MAX_NESTING`] in a knockout group by layer.
    fn is_kept(&self) -> bool {
        match self.keeps {
            Keeps::Loose | Keeps::Plain => false,
            Keeps::Elements => self.loose || self.plain_groups != 1 || self.depth > MAX_NESTING + 1,
            Keeps::Whole => true,
        }
    }

    /// Adds the objects of the frame `inner`, which ends in this one. One clip in another with nothing else in
    /// it counts as an object: the builder reads two of one open path as a path that isn't painted, and the
    /// paths are not compared here.
    fn add_objects(&mut self, inner: &Self) {
        let unpainted = !inner.loose && inner.plain_groups == 0;
        if unpainted && !inner.empty_clip {
            self.empty_clip |= inner.keeps == Keeps::Loose;
            return;
        }
        self.depth = self.depth.max(inner.depth.saturating_add(1));
        if inner.keeps == Keeps::Loose {
            self.loose |= inner.loose || unpainted;
            self.plain_groups = self.plain_groups.saturating_add(inner.plain_groups);
        } else if inner.is_kept() {
            self.loose = true;
        } else {
            self.plain_groups = self.plain_groups.saturating_add(1);
        }
    }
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
    /// A box in user space that holds all the path's points, those of its curves' control points
    /// included (`None`: the path is empty).
    bounds: Option<Rect>,
    /// The [`Self::bounds`] of the path that ended last.
    ended: Option<Rect>,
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
                self.begin(point(x, y));
                self.segment([point(x + r.2.as_f64(), y + r.3.as_f64())]);
                self.close();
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
        let path = std::mem::replace(self, Self { begun: self.begun, ended: self.bounds, ..Self::default() });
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
        self.reach(start);
    }

    /// The path has `point`.
    fn reach(&mut self, point: kurbo::Point) {
        self.bounds = Some(self.bounds.map_or(Rect::from_points(point, point), |b| b.union_pt(point)));
    }

    /// A segment through `points`. The interpreter leaves out one with no point before it.
    fn segment<const N: usize>(&mut self, points: [kurbo::Point; N]) {
        let Some(start) = self.start else { return };
        if self.closed {
            self.begin(start);
        }
        self.built = true;
        self.leaves |= points.iter().any(|p| *p != start);
        points.into_iter().for_each(|p| self.reach(p));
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
pub(crate) fn cm_matrix(t: &craft::pdf::syntax::content::ops::Transform) -> Affine {
    Affine::new([t.0.as_f64(), t.1.as_f64(), t.2.as_f64(), t.3.as_f64(), t.4.as_f64(), t.5.as_f64()])
}

/// A marked-content tag as [`Scan::tags`] keeps it: its FNV-1a hash (the tags are only compared,
/// and a page can have millions).
pub(crate) fn tag_key(tag: &[u8]) -> u64 {
    tag.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Why the walk of a page stopped before its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    /// The content ends inside an instruction, can't be decoded, or passes a limit of the reader
    /// that it doesn't report apart from damage.
    Incomplete,
    /// More operators on the page, its forms included, than this limit ([`page_ops_limit`]).
    Operators(usize),
    /// More operators in the forms alone than this limit ([`MAX_OPS`] for each chunk of the file), a
    /// form drawn again counted again.
    FormOperators(usize),
    /// This many marked-content sequences ([`MAX_TAGS`] for each chunk of the file).
    Tags(usize),
    /// One instruction or comment fills a window of this many bytes ([`MAX_WINDOW`]).
    Instruction(usize),
    /// No memory for the next window of content, or for what is noted of more operators than one chunk
    /// may have.
    Memory,
    /// Forms drawn within each other past [`MAX_DEPTH`].
    FormDepth,
    /// More bytes of form content than this limit ([`form_content_limit`] for each chunk of the file), a
    /// form drawn again counted again.
    FormContent(usize),
    /// One form with filters decodes to this many bytes or more, the reader's limit for a stream.
    FormSize(usize),
}

impl Cut {
    /// The error of an import that this stopped.
    fn error(self) -> PdfError {
        match self {
            Self::Incomplete => incomplete_content(),
            Self::Operators(max) => {
                PdfError::Parse(format!("a page draws with more than {max} operators, the most that can be read; no document was imported"))
            }
            Self::FormOperators(max) => {
                PdfError::Parse(format!("the forms a page draws have more than {max} operators, the most that can be read; no document was imported"))
            }
            Self::Tags(max) => {
                PdfError::Parse(format!("a page has {max} or more marked-content sequences, more than can be read; no document was imported"))
            }
            Self::Instruction(max) => PdfError::Parse(format!(
                "one instruction or comment of a page takes {max} bytes or more, more than can be read; no document was imported"
            )),
            Self::Memory => no_memory(),
            Self::FormDepth => {
                PdfError::Parse(format!("a page draws forms more than {MAX_DEPTH} levels deep, more than can be read; no document was imported"))
            }
            Self::FormContent(max) => PdfError::Parse(format!(
                "the forms a page draws have more than {max} bytes of content, the most that can be read; no document was imported"
            )),
            Self::FormSize(max) => {
                PdfError::Parse(format!("a form of a page decodes to {max} bytes or more, more than can be read; no document was imported"))
            }
        }
    }
}

/// The error of an import that has no memory for more of a page.
pub(crate) fn no_memory() -> PdfError {
    PdfError::Parse("there is not enough memory to read a page; no document was imported".into())
}

/// The most operators walked on the page of the dictionary `page`: `max` ([`MAX_OPS`] for each chunk of
/// the file), or as many as the bytes the file has for its content where that is more (before its
/// filters; a stream listed again counts once). Content written out has fewer operators than bytes, so a
/// page isn't refused for being large. What the page's forms add stays within `max` on any page, so forms
/// drawn within each other many times over still stop there. A 32-bit build keeps `max` for the page too:
/// the document of a larger page would not fit its memory.
fn page_ops_limit(page: &Dict<'_>, max: usize) -> usize {
    if !cfg!(target_pointer_width = "64") {
        return max;
    }
    let mut streams: Vec<Stream<'_>> = Vec::new();
    if let Some(stream) = page.get::<Stream<'_>>(b"Contents") {
        streams.push(stream);
    } else if let Some(array) = page.get::<Array<'_>>(b"Contents") {
        let mut listed = HashSet::new();
        streams.extend(array.iter::<Stream<'_>>().filter(|stream| listed.insert(stream.obj_id())));
    }
    streams.iter().fold(0, |len: usize, s| len.saturating_add(s.raw_data().len())).max(max)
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

/// [`MAX_TAGS`], lowered by tests that need a page past it.
#[cfg(not(test))]
const fn max_tags() -> usize {
    MAX_TAGS
}

#[cfg(test)]
thread_local! {
    /// The marked-content limit for one chunk that tests can lower on this thread.
    pub(crate) static TEST_MAX_TAGS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_TAGS) };
}

#[cfg(test)]
fn max_tags() -> usize {
    TEST_MAX_TAGS.with(std::cell::Cell::get)
}

#[cfg(not(test))]
const fn max_ink_changes() -> usize {
    MAX_INK_CHANGES
}

#[cfg(test)]
thread_local! {
    /// The ink change limit for one chunk that tests can lower on this thread.
    pub(crate) static TEST_MAX_INK_CHANGES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_INK_CHANGES) };
}

#[cfg(test)]
fn max_ink_changes() -> usize {
    TEST_MAX_INK_CHANGES.with(std::cell::Cell::get)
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
    /// Optional content just began: the form drawn next can be a layer's ([`Self::takes_layer_form`]),
    /// for whose box the builder keeps no group.
    layer_begins: bool,
    /// The index in [`Scan::tags`] of the last optional content that began.
    layer_tag: usize,
    /// The operators walked so far, those of forms included.
    ops: usize,
    /// [`Self::max_ops`] until the walk passes it, then [`page_ops_limit`].
    max_page_ops: usize,
    /// The memory for operators, marked content, ink changes and active decoded content past the limits of one chunk.
    /// This is `None` for a file of one chunk.
    room: Option<[Room; 4]>,
    /// The chunks of the file, for each of which the page may have [`MAX_FORM_CONTENT`], [`MAX_TAGS`] and
    /// [`MAX_INK_CHANGES`].
    chunks: Chunks,
    /// The page's dictionary, taken when its content is measured for [`Self::max_page_ops`].
    unmeasured: Option<Dict<'p>>,
    /// The operators of forms among them.
    form_ops: usize,
    /// [`MAX_OPS`] for each chunk of the file: the most of [`Self::form_ops`], [`Self::hidden_ops`] and
    /// [`Self::nested_ops`].
    max_ops: usize,
    max_form_bytes: usize,
    /// The bytes of form content walked so far ([`MAX_FORM_CONTENT`] for each chunk of the file).
    form_content: usize,
    /// The bytes of owned decoded content held by the current walk and its enclosing streams.
    active_content: usize,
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
    /// Tracks changes to graphics state parameters after a possible skipped save.
    /// Once set, it stays set for the rest of the page.
    compositing_lost: bool,
    /// The interpreter may have skipped a save in a pattern cell, a soft mask or a glyph, so the clips there
    /// aren't known ([`NestedClip`]). Once set, it stays set for the rest of the page.
    nested_state_lost: bool,
    /// How many clips and forms were opened while it is checked whether hidden layers can be read too.
    clips: usize,
    transfer_seen: bool,
    transfer_restore_uncertain: bool,
    /// The text shown since the last painted path.
    text: TextOverprint,
    /// The path being built.
    path: BuiltPath,
    /// `W` or `W*` makes the path being built a clip once it is painted.
    pending_clip: bool,
    /// How many states were saved when the content stream walked now began ([`Self::saves`]).
    stream_floor: (usize, usize),
    /// How many levels of marked content were open when the content stream walked now began.
    marked_floor: usize,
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
        self.layer_begins = false;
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
        let shows = ocgs.marked_on(dict, id, &drawn, true) && ocgs.marked_on(dict, id, &shown, true);
        let prints = shows && ocgs.marked_on(dict, id, &printed, true);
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
            frame.loose = true;
            frame.hidden_art |= hidden;
            frame.shown_art |= !hidden && layer_on;
        }
    }

    /// Record invisible text that an all-on copy draws: it paints nothing, but the builder adds it as an
    /// object of the group it is in.
    fn reopen_unpainted(&mut self) {
        if self.check_reopen
            && self.reopen_level().0
            && let Some(frame) = self.frames.last_mut()
        {
            frame.loose = true;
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

    /// A clip or a form begins. `keeps`: when the builder keeps the art drawn in it as one group on one
    /// layer.
    fn open_frame(&mut self, keeps: Keeps) {
        if !self.check_reopen {
            return;
        }
        self.clips = self.clips.saturating_add(1);
        if self.frames.len() >= MAX_STATES {
            self.reopen_unsafe = true;
            return;
        }
        self.frames.push(ReopenFrame { keeps, ..ReopenFrame::default() });
    }

    /// Whether the form `dict`, drawn next, is that of a layer this app wrote ([`crate::forms::LAYER_FORM`]),
    /// the first form in its optional content with no clip before it.
    fn takes_layer_form(&mut self, dict: &Dict<'_>) -> bool {
        std::mem::take(&mut self.layer_begins) && dict.get::<bool>(crate::forms::LAYER_FORM.as_bytes()) == Some(true) && !dict.contains_key(b"Group")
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
            self.reopen_unsafe |= frame.is_kept() && ((frame.hidden_art && on) || (frame.shown_art && off));
            if let Some(outer) = self.frames.last_mut() {
                // Art no tag routes settles nothing.
                let claim = Claim { on, off, settled: frame.art && (on || off) };
                outer.claim.merge(claim);
                if claim.settled {
                    outer.first_art.merge(claim);
                }
                outer.add_objects(&frame);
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
        self.ocgs.marked_on(d, id, &|i| all_on || !self.off.contains(i), !all_on)
    }

    /// The group whose layer content marked with `d` (`id`) goes to, where `first` is the one
    /// [`Ocgs::group_of`] gives. Visible membership content goes to a noted group that is on and shows
    /// it: the one in the visibility expression ([`Self::group_that_shows`]), which takes precedence over
    /// `/OCGs` and `/P` where it is valid (ISO 32000-1, 8.11.2.2), else the first in `/OCGs`. `None` leaves
    /// it on the layer round it, also under the policies `AnyOff` and `AllOff`, whose content shows because
    /// a group is off. Use `first` when no member is on or when the content is hidden.
    fn shown_group(&self, d: &Dict<'_>, id: Option<ObjectIdentifier>, first: Option<usize>, shown: bool) -> Option<usize> {
        if !shown || !is_membership(d, id) {
            return first;
        }
        let on = |id: &ObjectIdentifier| self.ocgs.noted_on(*id).is_some();
        if let Some(expr) = d.get::<Array<'_>>(b"VE").filter(|expr| self.ocgs.visibility_expression(expr, &on, 0).is_some()) {
            return self.group_that_shows(&expr, false);
        }
        if matches!(d.get::<Name<'_>>(b"P").as_deref(), Some(b"AnyOff" | b"AllOff")) {
            return None;
        }
        if first.is_some_and(|g| self.ocgs.is_on(g)) {
            return first;
        }
        let groups = d.get::<Array<'_>>(b"OCGs");
        let mut groups = groups.iter().flat_map(|a| a.raw_iter()).filter_map(|i| i.as_obj_ref());
        groups.find_map(|id| self.ocgs.noted_on(id.into())).or(first)
    }

    /// The first noted group that is on in the part `expr` of a visibility expression. Groups under an odd
    /// number of `/Not` operators don't count, nor do those in a part that doesn't show the content.
    /// `negated`: an odd number of `/Not` operators is round `expr`. A part deeper than
    /// [`Ocgs::visibility_expression`] reads has no value.
    fn group_that_shows(&self, expr: &Array<'_>, negated: bool) -> Option<usize> {
        let on = self.ocgs.visibility_expression(expr, &|id| self.ocgs.noted_on(*id).is_some(), 0)?;
        if on == negated {
            return None;
        }
        let mut entries = expr.raw_iter();
        let MaybeRef::NotRef(Object::Name(operator)) = entries.next()? else { return None };
        let negated = negated != (operator.as_ref() == b"Not");
        entries.find_map(|entry| match entry {
            // The groups of a valid expression are in the catalog.
            MaybeRef::Ref(group) if !negated => self.ocgs.noted_on(group.into()),
            MaybeRef::NotRef(Object::Array(nested)) => self.group_that_shows(&nested, negated),
            _ => None,
        })
    }

    fn begin_tagged_content(&mut self, dict: &Dict<'_>, id: ObjectIdentifier) -> Option<usize> {
        let on = self.optional_content_visible(dict, Some(id));
        self.begin(on);
        self.layer_begins = true;
        self.layer_tag = self.out.tags.len();
        let first = self.ocgs.group_of(dict, Some(id), self.xref);
        let seen = self.see(dict, Some(id));
        let shown = seen.map_or(self.is_visible(), |seen| seen.shows);
        let group = self.shown_group(dict, Some(id), first, shown);
        let group = group.map(|g| seen.map_or(g, |seen| self.ocgs.layer_for(g, seen)));
        // An all-on copy routes every tag to the same group, which claims an open clip or form
        // even when the tag draws nothing.
        if group.is_some() {
            self.reopen_claim(self.ocgs.layer_visible(group));
        }
        if !self.all_on && dict.get::<Name<'_>>(b"Type").as_deref() == Some(b"OCMD") {
            let routed_on = self.ocgs.layer_visible(group);
            let reopened_on = self.content_visible(dict, Some(id), true);
            // The builder can route to only one layer at a time. A changed policy cannot
            // be recovered reliably by that group, especially across nested tags.
            self.reopen_unsafe |= on != reopened_on || (reopened_on && self.is_visible() != routed_on);
            if self.is_visible() && !routed_on {
                // Visible membership artwork inherits its enclosing route when the layer of
                // each member would hide it in the original configuration.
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
        let first = self.ocgs.group_of(&oc, id, self.xref);
        let layer = self.see(&oc, id).and_then(|seen| {
            let group = self.shown_group(&oc, id, first, seen.shows)?;
            self.xobject_layer(group, seen, is_membership(&oc, id))
        });
        if layer.is_some() {
            self.reopen_claim(self.ocgs.layer_visible(layer));
            self.route_content(&oc, id, layer);
        }
        self.out.tags.push((Mark::xobject(xobject), layer));
        Some(levels)
    }

    /// The form or image that [`Self::begin_xobject`] began in `levels` levels ends, and its level with it.
    fn end_xobject(&mut self, levels: usize) {
        if self.visible.len() > levels {
            self.end();
        }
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
    fn reopen_hidden_form(&mut self, form: &Stream<'p>, res: &Resources<'p>, depth: u32, state: HiddenState) {
        let dict = form.dict();
        let levels = self.visible.len();
        let frames = self.frames.len();
        self.begin(true);
        let drawn = self.reopen_xobject_on(dict);
        if let Some(top) = self.reopen.last_mut() {
            top.0 &= drawn;
        }
        if self.reopen_level().0 {
            let compositing = if self.compositing_lost { Compositing::UNKNOWN } else { state.compositing };
            self.open_frame(compositing.keeps_group(dict));
            let inside = HiddenState { compositing: state.compositing.inside(dict), ..state };
            let complete = self.walk_hidden_form(form, res, depth, inside);
            self.reopen_unsafe |= !complete;
        }
        self.close_frames(frames);
        self.end_past(levels);
    }

    /// Reads a hidden form and returns whether the walk read it whole.
    fn walk_hidden_form(&mut self, form: &Stream<'p>, res: &Resources<'p>, depth: u32, state: HiddenState) -> bool {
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
        self.with_active_content(data, |walk, data| walk.hidden_form_ops(data, &inner, depth, state)).unwrap_or(false)
    }

    /// Walks the operators of a hidden form and returns whether the walk completed.
    fn hidden_form_ops(&mut self, data: &[u8], inner: &Resources<'p>, depth: u32, mut state: HiddenState) -> bool {
        // An `EMC` in the form never ends content tagged outside it.
        let levels = self.visible.len();
        // The interpreter saves once for the form and once for its content stream.
        let form_saves = state.saves + 2;
        // Each `q` saves the open frame count and the state.
        let mut saved = Vec::new();
        let mut skipped_saves = 0usize;
        let mut has_path = false;
        // `W` or `W*` makes the path being built a clip once it is painted.
        let mut clip = false;
        let mut text_clip = TextClip::default();
        let mut iter = TypedIter::new(data);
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
                    self.open_frame(Keeps::Loose);
                }
            }
            match op {
                TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                    self.begin(true);
                    if let Some((dict, id)) = marked_content_oc(bdc.1, inner) {
                        // An all-on copy routes a tag in hidden content to its first group, as
                        // `begin_tagged_content` does.
                        let layer_on = self.ocgs.routed_layer_visible(&dict, id, self.xref);
                        if let Some(layer_on) = layer_on {
                            self.reopen_claim(layer_on);
                        }
                        self.reopen_route(&dict, Some(id), layer_on);
                    }
                }
                TypedInstruction::BeginMarkedContent(_) => self.begin(true),
                TypedInstruction::EndMarkedContent(_) if self.visible.len() > levels => self.end(),
                TypedInstruction::SaveState(_) if saved.len() < MAX_STATES => saved.push((self.frames.len(), state)),
                TypedInstruction::SaveState(_) => skipped_saves += 1,
                TypedInstruction::RestoreState(_) if skipped_saves > 0 => skipped_saves -= 1,
                TypedInstruction::RestoreState(_) => {
                    if let Some((frames, before)) = saved.pop() {
                        self.close_frames(frames);
                        state = before;
                    }
                }
                TypedInstruction::SetGraphicsState(gs) => {
                    if let Some(d) = inner.get_ext_g_state(gs.0) {
                        self.note_parameters(form_saves + saved.len(), &d);
                        state.compositing.set(&d);
                        if let Some(font) = state_font(&d) {
                            state.outline_font = is_outline_font(&font);
                        }
                    }
                }
                TypedInstruction::ClipNonZero(_) | TypedInstruction::ClipEvenOdd(_) => clip = true,
                TypedInstruction::BeginText(_) => text_clip.begin(),
                TypedInstruction::EndText(_) if text_clip.end() => self.open_frame(Keeps::Loose),
                TypedInstruction::TextRenderingMode(mode) => state.text_mode = mode.0.as_i64(),
                TypedInstruction::TextFont(t) => state.outline_font = inner.get_font(t.0).is_some_and(|font| is_outline_font(&font)),
                // As in the page's walk, a shading that is missing from the resources draws nothing.
                TypedInstruction::Shading(s) if inner.get_shading(s.0).is_some() => self.reopen_drawn(),
                TypedInstruction::ShowText(_)
                | TypedInstruction::ShowTexts(_)
                | TypedInstruction::NextLineAndShowText(_)
                | TypedInstruction::ShowTextWithParameters(_)
                    if self.reopen_level().0 && shows_glyphs(&op) =>
                {
                    self.follow_hidden_text(&mut text_clip, state);
                }
                TypedInstruction::InlineImage(i) => self.reopen_drawn_xobject(i.0.dict()),
                TypedInstruction::XObject(x) => {
                    if let Some(s) = inner.get_x_object(x.0) {
                        self.hidden_xobject(&s, inner, depth, HiddenState { saves: form_saves + saved.len(), ..state });
                    }
                }
                _ => {}
            }
        }
        blank_tail(data.get(iter.committed()..).unwrap_or_default())
    }

    fn follow_hidden_text(&mut self, text_clip: &mut TextClip, state: HiddenState) {
        text_clip.show(state.text_mode);
        match state.text_mode {
            3 => self.reopen_unpainted(),
            // The glyphs only clip.
            7 if state.outline_font => {}
            // Type 3 glyphs can paint in mode 7, and so can those of a font the walk does not know.
            7 => self.reopen_unsafe = true,
            _ => self.reopen_drawn(),
        }
    }

    /// An XObject drawn in hidden content, which the interpreter leaves out and an all-on copy
    /// draws.
    fn hidden_xobject(&mut self, xobject: &Stream<'p>, res: &Resources<'p>, depth: u32, state: HiddenState) {
        if !self.check_reopen || self.reopen_unsafe {
            return;
        }
        let d = xobject.dict();
        match d.get::<Name<'_>>(b"Subtype").as_deref() {
            Some(b"Image") => self.reopen_drawn_xobject(d),
            Some(b"Form") if d.get::<[f32; 4]>(b"BBox").is_some() => self.reopen_hidden_form(xobject, res, depth + 1, state),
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
    fn open_state_frame(&mut self, keeps: Keeps) {
        self.open_frame(keeps);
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
        let most = self.chunks.count(max_ink_changes());
        self.inks_cut |= !self.out.paint_inks.set(k, s.inks[usize::from(stroke)], most);
        self.inks_cut |= !self.out.text_inks.set(k, std::mem::take(&mut self.text_inks).map(RunInk::ink), most);
    }

    /// The interpreter shows text. An operator without a glyph (`() Tj`) draws nothing: its graphics
    /// state counts for none of the text around it.
    fn shown(&mut self, op: &TypedInstruction<'_, '_>, res: &Resources<'p>, depth: u32, text_clip: &mut TextClip) {
        if !shows_glyphs(op) {
            return;
        }
        // Glyphs that clip put a clip before the next form, whether or not reopening is checked.
        self.layer_begins &= !self.states.last().is_some_and(|state| (4..=7).contains(&state.images.text_mode));
        if self.check_reopen
            && self.reopen_level().0
            && let Some(state) = self.states.last()
        {
            let mode = state.images.text_mode;
            text_clip.show(mode);
            if mode == 3 {
                self.reopen_unpainted();
            } else if mode != 7 || state.images.font.is_some() {
                self.reopen_drawn();
            }
        }
        if !self.is_visible() {
            return;
        }
        let s = self.state();
        self.text_images(&s.images, op, res, depth);
        self.overprinting(s.fill || s.stroke);
        let now = TextOverprint::All { fill: s.fill, stroke: s.stroke };
        self.text = if self.text == TextOverprint::None || self.text == now { now } else { TextOverprint::Mixed };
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

    /// Select the interpreter's pattern and record an external tiling stream it skipped.
    fn pattern(name: &Name<'_>, res: &Resources<'p>) -> (Option<Object<'p>>, bool) {
        let external = std::iter::successors(Some(res), |r| r.parent())
            .find_map(|r| {
                if r.patterns.get::<Object<'_>>(&**name).is_some() {
                    return Some(false);
                }
                r.patterns.get::<Dict<'_>>(&**name).filter(|d| d.get::<u8>(b"PatternType") == Some(1) && d.contains_key(b"F")).map(|_| true)
            })
            .unwrap_or(false);
        (res.get_pattern(name), external)
    }

    /// A paint selection changes one side of the graphics state. Shading dictionaries
    /// are returned for the page ink scan, and tiling streams are kept until paint.
    fn pattern_selection(op: &TypedInstruction<'_, '_>, res: &Resources<'p>) -> Option<(bool, Option<Object<'p>>, bool)> {
        let (stroke, name) = match op {
            TypedInstruction::NonStrokeColorNamed(c) => (false, c.1),
            TypedInstruction::StrokeColorNamed(c) => (true, c.1),
            TypedInstruction::ColorSpaceNonStroke(cs) if !is_pattern_space(cs.0, res) => (false, None),
            TypedInstruction::ColorSpaceStroke(cs) if !is_pattern_space(cs.0, res) => (true, None),
            TypedInstruction::NonStrokeColor(_)
            | TypedInstruction::NonStrokeColorDeviceRgb(_)
            | TypedInstruction::NonStrokeColorDeviceGray(_)
            | TypedInstruction::NonStrokeColorCmyk(_) => (false, None),
            TypedInstruction::StrokeColor(_)
            | TypedInstruction::StrokeColorDeviceRgb(_)
            | TypedInstruction::StrokeColorDeviceGray(_)
            | TypedInstruction::StrokeColorCmyk(_) => (true, None),
            _ => return None,
        };
        let (pattern, external) = name.map_or((None, false), |name| Self::pattern(name, res));
        Some((stroke, pattern, external))
    }

    /// Keep the tiling stream until paint, or return the shading dictionary.
    fn set_tiling(slot: &mut TilingPaint<'p>, pattern: Option<Object<'p>>, external: bool, depth: u32) -> Option<Dict<'p>> {
        *slot = TilingPaint { external, depth, ..TilingPaint::default() };
        match pattern {
            Some(Object::Stream(stream)) => {
                slot.stream = Some(Rc::new(stream));
                None
            }
            Some(Object::Dict(shading)) => Some(shading),
            _ => None,
        }
    }

    /// Inspect a tiling cell when it paints. Its operations never affect page alignment.
    fn paint_patterns(&mut self, state: &ImageState<'p>, sides: [bool; 2], parent: &Resources<'p>) {
        for (used, selection) in sides.into_iter().zip(&state.tiling) {
            if used {
                self.out.external_data |= selection.external;
                if let Some(stream) = &selection.stream {
                    self.pattern_images(stream, parent, selection.depth);
                }
            }
        }
    }

    /// Leaves out some art of cells, soft masks or glyphs: what it hides and what its images are is not known.
    fn cut_nested(&mut self) {
        self.reopen_unsafe = true;
        self.out.nested_images_cut = true;
    }

    fn pattern_images(&mut self, pattern: &Stream<'p>, parent: &Resources<'p>, depth: u32) {
        if depth >= MAX_DEPTH {
            return self.cut_nested();
        }
        let key = pattern.cache_key();
        if let Some(read) = self.out.pattern_mixed_images.get(&key) {
            if read.depth <= depth {
                return;
            }
        } else if self.out.pattern_mixed_images.len() >= MAX_INKS {
            return self.cut_nested();
        }
        // Enter before descending to break cycles. A shallower visit can read forms that
        // the earlier visit reached at the depth limit.
        let previous = self.out.pattern_mixed_images.insert(key, PatternImages { depth, images: HashSet::new() });
        let resources = Resources::from_scope(Some(pattern.dict().get::<Dict<'_>>(b"Resources").unwrap_or_default()), parent.clone());
        let mut spaces = ScopedImageSpaces { mixed: previous.map_or_else(HashSet::new, |read| read.images), ..Default::default() };
        self.scan_nested_stream(pattern, &resources, depth, &mut spaces, ImageState::in_stream());
        self.out.note_nested_reading(NestedArt::Cell(key), !spaces.cut);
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
        if decoded.is_none() {
            images.cut = true;
            self.cut_nested();
        }
        decoded
    }

    fn nested_stream_images(
        &mut self,
        stream: &Stream<'p>,
        res: &Resources<'p>,
        depth: u32,
        images: &mut ScopedImageSpaces,
        state: ImageState<'p>,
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
        let len = data.len();
        // A bounded filtered decode may return a prefix at the limit.
        let whole = len < remaining || stream.filters().is_empty();
        let complete = self.with_active_content(data, |walk, data| walk.nested_image_ops(data, res, depth, images, state))?;
        (whole && complete).then_some(len)
    }

    /// Follows nested artwork for image diagnostics and returns whether the walk completed.
    fn nested_image_ops(&mut self, data: &[u8], res: &Resources<'p>, depth: u32, images: &mut ScopedImageSpaces, mut state: ImageState<'p>) -> bool {
        let mut saved = Vec::new();
        let mut skipped_saves = 0usize;
        let mut visibility = Vec::new();
        let mut path = NestedPath::default();
        let mut iter = TypedIter::new(data);
        while let Some(op) = iter.next() {
            self.nested_ops += 1;
            if self.nested_ops > self.max_ops {
                return false;
            }
            let (visible, reopened) = visibility.last().copied().unwrap_or((true, true));
            let sides = path.follow(&op, &mut state.clip);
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
            if let Some((stroke, selection, external)) = Self::pattern_selection(&op, res) {
                Self::set_tiling(&mut state.tiling[usize::from(stroke)], selection, external, depth + 1);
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
                    self.nested_image(i.0, res, images, &state);
                }
                TypedInstruction::XObject(x) if visible || reopened => {
                    self.nested_xobject_images(x.0, res, depth, images, &state, (visible, reopened));
                }
                TypedInstruction::SaveState(_) if saved.len() < MAX_STATES => {
                    saved.push(state.clone());
                    self.nested_state_lost |= !state.clip.save();
                }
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
        blank_tail(data.get(iter.committed()..).unwrap_or_default())
    }

    /// The XObject `name` that the interpreter draws. Notes when the one the innermost resources with that
    /// name hold has its data in another file, which the interpreter leaves out or draws an outer one of the
    /// same name for. `visible`: whether the content that draws it shows in this pass. `forms`: whether the
    /// interpreter draws forms there ([`Self::skips_forms`], [`NestedClip`]).
    fn xobject(&mut self, name: &Name<'_>, res: &Resources<'p>, visible: bool, forms: bool) -> Option<Stream<'p>> {
        if let Some(own) = res.x_objects.get::<Stream<'_>>(&**name) {
            return Some(own);
        }
        if visible && !self.out.external_data {
            self.note_external_data(name, res, forms);
        }
        res.parent().and_then(|outer| outer.get_x_object(name))
    }

    /// Notes that the XObject `name`, if it shows, has its data in another file (`/F`). Forms show only where
    /// `forms` is set. An image in clips that leave no area counts, since the import reads images there.
    fn note_external_data(&mut self, name: &Name<'_>, res: &Resources<'p>, forms: bool) {
        let Some(dict) = std::iter::successors(Some(res), |r| r.parent()).find_map(|r| r.x_objects.get::<Dict<'_>>(&**name)) else { return };
        if !forms && dict.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Form") {
            return;
        }
        let shows = dict.get::<Dict<'_>>(b"OC").is_none_or(|oc| {
            let id = dict.get_ref(b"OC").map(ObjectIdentifier::from);
            self.optional_content_visible(&oc, id)
        });
        self.out.external_data = shows && dict.contains_key(b"F");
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
        // The interpreter skips the forms drawn in clips that leave no area.
        let forms = self.nested_state_lost || !state.clip.bounds.is_some_and(is_without_area);
        let Some(st) = self.xobject(name, res, visible.0, forms) else { return };
        let dict = st.dict();
        match dict.get::<Name<'_>>(b"Subtype").as_deref() {
            Some(b"Image") if self.note_xobject_visibility(dict, visible) => self.nested_image(&st, res, images, state),
            Some(b"Form") if dict.get::<[f32; 4]>(b"BBox").is_some() && self.note_xobject_visibility(dict, visible) => {
                let resources = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
                let inner = Resources::from_scope(resources, res.clone());
                let mut state = state.clone();
                self.nested_state_lost |= !state.clip.enter_form(form_matrix(dict));
                self.enter_form_mask(dict, &mut state.mask);
                self.scan_nested_stream(&st, &inner, depth + 1, images, state);
            }
            _ => {}
        }
    }

    /// Follows an image that a cell, a soft mask or a glyph draws: the soft mask and the tiling cell that it is
    /// painted with, and the color space that it names in `res`.
    fn nested_image(&mut self, st: &Stream<'_>, res: &Resources<'p>, images: &mut ScopedImageSpaces, state: &ImageState<'p>) {
        self.paint_image_mask(st.dict(), state.mask);
        self.paint_stencil_pattern(st.dict(), state, res);
        let Some(name) = crate::import_image::resource_name(st) else { return };
        if self.nested_image_notes >= MAX_NESTED_IMAGE_NOTES {
            images.cut = true;
            self.out.nested_images_cut = true;
            return;
        }
        let space = res.get_color_space(&name);
        let key = image_key(st);
        let added = if crate::import_image::mixed_ink_space(space.as_ref()).is_some() { images.mixed.insert(key) } else { images.other.insert(key) };
        self.nested_image_notes += usize::from(added);
    }

    /// Follows the tiling cell that an image mask paints with, which is the one of fills. Another image (`dict`)
    /// paints with none.
    fn paint_stencil_pattern(&mut self, dict: &Dict<'_>, state: &ImageState<'p>, res: &Resources<'p>) {
        if crate::import_image::is_image_mask(dict) {
            self.paint_patterns(state, [true, false], res);
        }
    }

    fn begin_nested_image_read(&mut self, scope: NestedImageRead, resources: u128, depth: u32) -> bool {
        let at_capacity = self.nested_image_reads.len() >= MAX_INKS;
        match self.nested_image_reads.entry((scope, resources)) {
            std::collections::hash_map::Entry::Occupied(mut read) if *read.get() > depth => *read.get_mut() = depth,
            std::collections::hash_map::Entry::Vacant(read) if !at_capacity => {
                read.insert(depth);
            }
            std::collections::hash_map::Entry::Vacant(_) => {
                if let NestedImageRead::Mask(index) = scope
                    && let Some(reading) = self.masks.get(index)
                {
                    self.out.note_nested_reading(NestedArt::Mask(reading.id), false);
                }
                self.cut_nested();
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
        if let Some(font) = state_font(state) {
            selection.font = self.select_type3(Some(font), name, b" gs", res);
        }
        selection.clip.unmeasured |= state.contains_key(b"D");
    }

    fn text_images(&mut self, state: &ImageState<'p>, op: &TypedInstruction<'_, '_>, parent: &Resources<'p>, depth: u32) {
        // Type 3 glyphs ignore clipping-only mode and still draw. Invisible text
        // draws neither the glyph procedure nor its current mask.
        if state.text_mode == 3
            || (state.font.is_none() && (state.text_mode == 7 || (state.mask.is_none() && state.tiling.iter().all(TilingPaint::is_empty))))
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
        let Some(selected) = self.selected_fonts.get(&key).cloned() else { return self.cut_nested() };
        let Some(procedures) = selected.font.get::<Dict<'_>>(b"CharProcs") else { return };
        self.note_type3_keys(&selected.font);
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
            let decoded = self.scan_nested_stream(&stream, &resources, depth + 1, &mut spaces, ImageState::in_stream());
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
            self.cut_nested();
            return HashMap::new();
        };
        let mut encoding = if let Some(base) = type3_base_encoding(font) {
            let limit = MAX_INKS.saturating_sub(self.type3_base_names).min(1024);
            let mut keys = procedures.keys();
            let mut whole = true;
            let names: Vec<_> = keys
                .by_ref()
                .take(limit)
                .filter(|name| {
                    self.type3_base_names += 1;
                    let fits = name.as_ref().len() <= MAX_NAME_BYTES;
                    whole &= fits;
                    fits
                })
                .collect();
            if !whole || keys.next().is_some() {
                self.cut_nested();
            }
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
        let Some(stream) = mask.get::<Stream<'_>>(b"G") else {
            let dict = mask.get::<Dict<'_>>(b"G")?;
            return (dict.contains_key(b"F")
                && dict.get::<Dict<'_>>(b"OC").is_none_or(|oc| self.optional_content_visible(&oc, dict.get_ref(b"OC").map(Into::into))))
            .then_some(MaskSelection::External);
        };
        let dict = stream.dict();
        let resources = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
        let resources = Resources::from_scope(resources, res.clone());
        let key = (id, luminosity, resource_key(&resources));
        if let Some(&index) = self.mask_indices.get(&key) {
            return Some(MaskSelection::Tracked { index, depth });
        }
        if self.masks.len() >= MAX_INKS {
            return Some(MaskSelection::Untracked(id));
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
        // A readable image mask replaces the graphics-state mask. The soft mask has priority.
        for key in [b"SMask".as_slice(), b"Mask"] {
            if dict.get::<Stream<'_>>(key).is_some() {
                return;
            }
            if !self.out.external_data && dict.get::<Dict<'_>>(key).is_some_and(|d| d.contains_key(b"F")) {
                self.out.external_data = true;
            }
        }
        self.paint_mask(mask);
    }

    fn paint_mask(&mut self, selection: Option<MaskSelection>) {
        let (index, depth) = match selection {
            Some(MaskSelection::Tracked { index, depth }) => (index, depth),
            Some(MaskSelection::External) => {
                self.out.external_data = true;
                return;
            }
            Some(MaskSelection::Untracked(id)) => {
                self.out.note_nested_reading(NestedArt::Mask(id), false);
                return self.cut_nested();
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
            // The interpreter draws the mask as a form.
            let mut state = ImageState::default();
            self.nested_state_lost |= !state.clip.enter_form(form_matrix(reading.stream.dict()));
            self.scan_nested_stream(&reading.stream, &reading.resources, depth, &mut spaces, state);
            self.out.note_nested_reading(NestedArt::Mask(reading.id), !spaces.cut);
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
            if let Some(f) = res.fonts.get::<Dict<'_>>(key.as_ref()) {
                self.note_font(&f);
            }
        }
    }

    /// Note font `f`, which the resources list or a graphics state selects.
    fn note_font(&mut self, f: &Dict<'_>) {
        let is_type3 = f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3");
        if is_type3 {
            self.note_type3_keys(f);
        }
        // A font is noted once for the document, so its glyph procedures are read only the
        // first time any page or form lists or selects it.
        let key = f.cache_key();
        if !self.fonts.contains_key(&key)
            && let Some(name) = font_name(f)
        {
            let embedded = embeds_glyphs(f);
            let is_colour = is_type3 && sets_glyph_colors(f);
            let to_unicode = f.get::<Object<'_>>(b"ToUnicode").is_some();
            self.fonts.insert(key, FontNote { name, embedded, vertical: vertical_metrics(f, embedded), is_type3, to_unicode, is_colour });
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
        }
        // The path being built, the clip it is to make and the marked content stay in the content
        // stream that began them: the interpreter drops or ends them where a form begins and ends.
        self.discard_path();
        let mut text_clip = TextClip::default();
        let own = self.saves();
        let floor = std::mem::replace(&mut self.stream_floor, own);
        let levels = self.visible.len();
        let marked_floor = std::mem::replace(&mut self.marked_floor, levels);
        self.walk_ops(&mut iter, res, depth, &mut text_clip);
        self.stream_floor = floor;
        self.marked_floor = marked_floor;
        while self.visible.len() > levels {
            self.end();
        }
        self.discard_path();
        if !blank_tail(data.get(iter.committed()..).unwrap_or_default()) {
            self.cut(Cut::Incomplete);
        }
        self.end_stream(saves);
    }

    /// Drop the path being built and the clip it is to make.
    fn discard_path(&mut self) {
        self.path = BuiltPath::default();
        self.pending_clip = false;
    }

    /// Note why the walk stopped before the content's end. The first reason stays: what is left
    /// unread after it looks unfinished too.
    fn cut(&mut self, why: Cut) {
        self.out.cut.get_or_insert(why);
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
        let mut text_clip = TextClip::default();
        loop {
            let (committed, needs_more) = {
                let mut ops = TypedIter::new_window(&window, exhausted);
                self.walk_ops(&mut ops, resources, 0, &mut text_clip);
                (ops.committed(), ops.needs_more())
            };
            if committed > window.len() {
                self.cut(Cut::Incomplete);
                break;
            }
            window.drain(..committed);
            if self.out.cut.is_some() {
                break;
            }
            if !needs_more || exhausted {
                // No success on an undecidable tail or on a parser stop before the source ends.
                // The typed iterator does not expose every malformed-operator failure.
                if !exhausted || !blank_tail(&window) {
                    self.cut(Cut::Incomplete);
                }
                break;
            }
            if window.len() >= limit {
                self.cut(Cut::Instruction(limit));
                break;
            }
            let want = window.len().max(CONTENT_WINDOW).min(limit.saturating_sub(window.len()));
            if window.try_reserve(want).is_err() {
                self.cut(Cut::Memory);
                break;
            }
            if content.read_into(&mut window, want) == 0 {
                exhausted = true;
            }
        }
        if content.truncated() {
            self.cut(Cut::Incomplete);
        }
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

    /// Marks compositing uncertain when `state` sets a compositing parameter and a save may be skipped.
    fn note_parameters(&mut self, saves: usize, state: &Dict<'_>) {
        if !(state.contains_key(b"ca") || state.contains_key(b"BM") || state.contains_key(b"SMask")) {
            return;
        }
        self.compositing_lost |= may_skip_save(saves, self.clips);
    }

    /// How a transparency group drawn now is composited.
    fn compositing(&self) -> Compositing {
        self.states.last().filter(|_| !self.compositing_lost).map_or(Compositing::UNKNOWN, |state| state.compositing)
    }

    /// The path that just ended is a clip from now on, if `W` or `W*` made it one (`clips`; ISO
    /// 32000-1 §8.5.4). Followed as the interpreter keeps the box round what its clips leave: a
    /// form's `/BBox` isn't one of them.
    fn clip_to_path(&mut self, clips: bool) {
        let followed = self.follows_state();
        let (true, Some(bounds), Some(state)) = (clips, self.path.ended, self.states.last_mut()) else { return };
        if followed {
            state.clip = clipped_by(state.clip, state.ctm, bounds);
        }
    }

    /// The clips set leave no area: the interpreter skips the forms drawn there.
    fn skips_forms(&self) -> bool {
        let clip = self.states.last().and_then(|s| s.clip);
        self.follows_state() && clip.is_some_and(is_without_area)
    }

    /// Checks room for owned decoded bytes held together and releases the charge when the walk returns.
    fn with_active_content<T>(&mut self, data: Cow<'_, [u8]>, walk: impl FnOnce(&mut Self, &[u8]) -> T) -> Option<T> {
        let enclosing = self.active_content;
        let owned = match &data {
            Cow::Owned(bytes) => bytes.len(),
            Cow::Borrowed(_) => 0,
        };
        let active = enclosing.saturating_add(owned);
        if self.room.as_mut().is_some_and(|[_, _, _, room]| room.check(active).is_err()) {
            self.cut(Cut::Memory);
            return None;
        }
        self.active_content = active;
        let result = walk(self, &data);
        drop(data);
        self.active_content = enclosing;
        Some(result)
    }

    fn walk_xobject(&mut self, s: &Stream<'p>, res: &Resources<'p>, depth: u32) {
        if !self.is_visible() {
            let state = HiddenState {
                text_mode: self.state().images.text_mode,
                outline_font: false,
                compositing: self.compositing(),
                saves: self.states.len(),
            };
            self.hidden_xobject(s, res, depth, state);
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
            self.cut(Cut::FormDepth);
            return;
        }
        let Ok(data) = s.decoded() else {
            self.cut(Cut::Incomplete);
            return;
        };
        self.form_content = self.form_content.saturating_add(data.len());
        let most = self.chunks.count(form_content_limit());
        if self.form_content > most {
            self.cut(Cut::FormContent(most));
            return;
        }
        // Ordinary filtered form decoders may return a prefix at their limit.
        // Reaching that bound cannot certify a complete form, even at an operator boundary.
        if !s.filters().is_empty() && data.len() >= self.max_form_bytes {
            self.cut(Cut::FormSize(self.max_form_bytes));
            return;
        }
        let _ = self.with_active_content(data, |walk, data| walk.walk_decoded_form(data, d, res, depth));
    }

    /// Walks the form's operators in its resource scope and restores the enclosing state.
    fn walk_decoded_form(&mut self, data: &[u8], d: &Dict<'p>, res: &Resources<'p>, depth: u32) {
        // A form with no resources uses the resources of the enclosing scope.
        let own = d.contains_key(b"Resources").then(|| d.get::<Dict<'_>>(b"Resources").unwrap_or_default());
        let inner = Resources::from_scope(own, res.clone());
        let levels = self.begin_xobject(d);
        self.save();
        if self.takes_layer_form(d) {
            self.out.layer_forms.insert(self.layer_tag);
        }
        self.concat(form_matrix(d));
        self.open_state_frame(self.compositing().keeps_group(d));
        if let Some(state) = self.states.last_mut().filter(|_| self.unkept == 0) {
            state.compositing = state.compositing.inside(d);
        }
        self.walk_form(data, &inner, d, depth + 1);
        self.restore();
        if let Some(levels) = levels {
            self.end_xobject(levels);
        }
    }

    /// Follow the image `st`, which is drawn here.
    fn walk_image(&mut self, st: &Stream<'_>, res: &Resources<'p>) {
        let levels = self.begin_xobject(st.dict());
        self.reopen_drawn();
        let images = self.state().images;
        self.paint_image_mask(st.dict(), images.mask);
        self.paint_stencil_pattern(st.dict(), &images, res);
        self.drawn_image(st, res);
        if let Some(levels) = levels {
            self.end_xobject(levels);
        }
    }

    /// Counts an operator `depth` forms deep: why the walk can't go on with it, if it can't.
    fn count_op(&mut self, depth: u32) -> Option<Cut> {
        self.ops += 1;
        if self.ops > self.max_page_ops
            && let Some(page) = self.unmeasured.take()
        {
            self.max_page_ops = page_ops_limit(&page, self.max_ops);
        }
        if self.ops > self.max_page_ops {
            return Some(Cut::Operators(self.max_page_ops));
        }
        self.form_ops += usize::from(depth > 0);
        if self.form_ops > self.max_ops {
            return Some(Cut::FormOperators(self.max_ops));
        }
        let tags = self.chunks.count(max_tags());
        if self.out.tags.len() >= tags {
            return Some(Cut::Tags(tags));
        }
        let made = [self.ops, self.out.tags.len(), self.out.paint_inks.0.len().max(self.out.text_inks.0.len())];
        let full = self
            .room
            .as_mut()
            .is_some_and(|[ops, tags, inks, _]| [ops, tags, inks].into_iter().zip(made).any(|(room, made)| room.check(made).is_err()));
        full.then_some(Cut::Memory)
    }

    /// Walk the operators of `iter`, which are `depth` forms deep.
    fn walk_ops(&mut self, iter: &mut TypedIter<'_>, res: &Resources<'p>, depth: u32, text_clip: &mut TextClip) {
        while let Some(op) = iter.next() {
            if let Some(why) = self.count_op(depth) {
                self.cut(why);
                return;
            }
            let strokes = self.path.follow(&op, self.states.last().is_some_and(|s| s.round_caps));
            if let Some(sides) = path_paint(&op, &mut self.path.begun) {
                self.follow_path_paint(sides, res);
                let clips = std::mem::take(&mut self.pending_clip);
                self.clip_to_path(clips);
                // The interpreter sets no clip for an empty path.
                if clips && self.path.ended.is_some() {
                    self.layer_begins = false;
                    self.open_state_frame(Keeps::Loose);
                }
            }
            if let Some((stroke, selection, external)) = Self::pattern_selection(&op, res)
                && let Some(state) = self.states.last_mut()
            {
                let shading = Self::set_tiling(&mut state.images.tiling[usize::from(stroke)], selection, external, depth);
                let ink = shading.and_then(|dict| self.shading_ink(&dict.get::<Object<'_>>(b"Shading")?));
                self.set_pattern(stroke, ink);
            }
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
                // The interpreter ignores an `EMC` without a sequence in its own content stream.
                TypedInstruction::EndMarkedContent(_) if self.visible.len() > self.marked_floor => self.end(),
                TypedInstruction::DashPattern(_) | TypedInstruction::ClipNonZero(_) | TypedInstruction::ClipEvenOdd(_) => {
                    if let Some(state) = self.states.last_mut() {
                        state.variable_storage = true;
                    }
                    if !matches!(op, TypedInstruction::DashPattern(_)) {
                        self.pending_clip = true;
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
                TypedInstruction::EndText(_) if text_clip.end() => self.open_state_frame(Keeps::Loose),
                TypedInstruction::Transform(t) => self.concat(cm_matrix(&t)),
                TypedInstruction::SaveState(_) => self.save(),
                TypedInstruction::RestoreState(_) => self.restore_in_stream(),
                TypedInstruction::SetGraphicsState(gs) => {
                    if let Some(d) = res.get_ext_g_state(gs.0) {
                        if let Some(font) = state_font(&d) {
                            self.note_font(&font);
                        }
                        let mut selection = self.state().images;
                        self.graphics_state_images(&mut selection, gs.0, &d, res, depth);
                        self.note_parameters(self.states.len(), &d);
                        let Some(s) = self.states.last_mut() else { continue };
                        s.images = selection;
                        s.compositing.set(&d);
                        let stroke = d.get::<bool>(b"OP");
                        s.stroke = stroke.unwrap_or(s.stroke);
                        // Without `/op`, `/OP` sets both.
                        s.fill = d.get::<bool>(b"op").or(stroke).unwrap_or(s.fill);
                        s.nonzero = d.get::<u8>(b"OPM").map_or(s.nonzero, |m| m != 0);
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
                    let visible = self.is_visible();
                    let forms = !self.skips_forms();
                    let Some(s) = self.xobject(x.0, res, visible, forms) else { continue };
                    self.walk_xobject(&s, res, depth);
                    if self.out.cut.is_some() {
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

/// The font that graphics state `state` selects: the first entry of its `Font` array, whose second is the
/// size (ISO 32000-1 §8.4.5).
fn state_font<'p>(state: &Dict<'p>) -> Option<Dict<'p>> {
    let font = state.get::<Array<'_>>(b"Font")?;
    let mut entries = font.iter::<Object<'_>>();
    let dict = entries.next()?.into_dict()?;
    entries.next()?.into_number()?;
    Some(dict)
}

/// Whether font `f` names a type other than Type 3, whose glyphs are content streams.
fn is_outline_font(f: &Dict<'_>) -> bool {
    f.get::<Name<'_>>(b"Subtype").is_some_and(|kind| kind.as_ref() != b"Type3")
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
/// glyphs). The limits of the walk hold for each of the file's `chunks`.
pub(crate) fn scan_page<'p>(
    page: &Page<'p>,
    ocgs: &mut Ocgs,
    all_on: bool,
    fonts: &mut FontNames,
    max_form_bytes: usize,
    chunks: Chunks,
) -> Result<Scan<'p>, PdfError> {
    let walked = walk_page(page, ocgs, all_on, false, fonts, max_form_bytes, chunks);
    #[cfg(any(test, feature = "read-count"))]
    FORM_CONTENT_WALKED.with(|n| n.set(n.get().saturating_add(walked.form_content)));
    let mut scan = walked.out;
    scan.form_content = walked.form_content;
    scan.type3_selections = walked
        .selected_fonts
        .into_iter()
        .map(|(key, font)| {
            let glyphs = font.font.get::<Dict<'_>>(b"CharProcs").map_or(0, |procedures| procedures.len());
            (key, (font.select, font.resources, glyphs))
        })
        .collect();
    scan.cut.map_or(Ok(scan), |why| Err(why.error()))
}

#[cfg(any(test, feature = "read-count"))]
thread_local! {
    /// The bytes of form content [`scan_page`] walked on this thread (tests).
    pub(crate) static FORM_CONTENT_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of form content a page's scan walks before it refuses the page, for each chunk of the file.
pub fn form_content_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = TEST_FORM_CONTENT_LIMIT.get() {
        return limit;
    }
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
    chunks: Chunks,
) -> Walker<'w, 'p> {
    #[cfg(not(test))]
    let max_nested_content = MAX_FORM_CONTENT;
    #[cfg(test)]
    let max_nested_content = TEST_MAX_NESTED_CONTENT.get();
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
        layer_begins: false,
        layer_tag: 0,
        ops: 0,
        max_page_ops: chunks.count(max_ops()),
        room: (chunks != Chunks::default()).then(|| {
            [
                Room::new(max_ops(), OP_MEMORY),
                Room::new(max_tags(), TAG_MEMORY),
                Room::new(max_ink_changes(), 2 * INK_MEMORY),
                Room::new(form_content_limit(), 1),
            ]
        }),
        chunks,
        unmeasured: Some(page.raw().clone()),
        form_ops: 0,
        max_ops: chunks.count(max_ops()),
        max_form_bytes,
        form_content: 0,
        active_content: 0,
        max_nested_content: chunks.count(max_nested_content),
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
        compositing_lost: false,
        nested_state_lost: false,
        clips: 0,
        transfer_seen: false,
        transfer_restore_uncertain: false,
        text: TextOverprint::None,
        path: BuiltPath::default(),
        pending_clip: false,
        stream_floor: (0, 0),
        marked_floor: 0,
        text_inks: [RunInk::None; 2],
        ink_index: HashMap::new(),
        inks_cut: false,
    };
    w.page(page);
    w.out.has_transfer_images |= w.transfer_seen && w.transfer_restore_uncertain;
    w.inks_cut |= !w.out.text_inks.set(w.out.paints.len(), w.text_inks.map(RunInk::ink), chunks.count(max_ink_changes()));
    let changes = w.out.paint_inks.0.len().max(w.out.text_inks.0.len());
    if w.out.cut.is_none()
        && let Some([_, _, room, _]) = &mut w.room
        && room.check(changes).is_err()
    {
        w.cut(Cut::Memory);
    }
    if w.inks_cut {
        w.out.inks.clear();
    }
    w.out.texts.push(w.text);
    w
}

/// Would reopening change visibility that the builder cannot retain through layer routing?
pub(crate) fn reopen_changes_visibility(page: &Page<'_>, ocgs: &mut Ocgs, max_form_bytes: usize, chunks: Chunks) -> Result<bool, PdfError> {
    let mut fonts = HashMap::new();
    let walk = walk_page(page, ocgs, false, true, &mut fonts, max_form_bytes, chunks);
    walk.out.cut.map_or(Ok(walk.reopen_unsafe), |why| Err(why.error()))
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
thread_local! {
    pub(crate) static TEST_FORM_CONTENT_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use vectorcraft_doc::source::with_free;
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};

    #[test]
    fn an_external_pattern_warns_without_hiding_the_outer_pattern_from_the_scan() {
        let tile = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 /Resources << >>";
        let content = "0 0 5 5 re f";
        let outer = format!("<< {tile} /Length {} >>\nstream\n{content}\nendstream", content.len());
        let inner = format!("<< {tile} /F (tile.raw) /Length 0 >>\nstream\n\nendstream");
        let page = PdfPage {
            resources: "/Pattern << /Tile 5 0 R >> /XObject << /Scope << /Pattern << /Tile 6 0 R >> >> >>".into(),
            ..PdfPage::new(100.0, 100.0, "")
        };
        let pdf = Pdf::new(std::sync::Arc::new(pdf_with(&[page], &[&outer, &inner], None))).unwrap();
        let page = &pdf.pages()[0];
        let parent = page.resources();
        let scope = parent.x_objects.get::<Dict<'_>>(b"Scope").unwrap();
        let resources = Resources::from_parent(scope.clone(), parent.clone());
        let outer_key = parent.patterns.get::<Stream<'_>>(b"Tile").unwrap().cache_key();
        for (operators, painted) in [(b"/Pattern cs /Tile scn".as_slice(), false), (b"/Pattern cs /Tile scn 30 30 20 20 re f", true)] {
            let mut ocgs = Ocgs::read(&pdf);
            let mut fonts = FontNames::new();
            let mut walk = walk_page(page, &mut ocgs, false, false, &mut fonts, 1024, Chunks::default());
            walk.walk_form(operators, &resources, &scope, 1);
            assert!(walk.out.cut.is_none());
            assert_eq!(walk.out.pattern_mixed_images.contains_key(&outer_key), painted);
            assert_eq!(walk.out.external_data, painted);
        }
    }

    /// A soft mask that the walk read whole counts as unread once an object uses it with other resources past the
    /// number of masks, or of readings, that the walk follows.
    #[test]
    fn a_soft_mask_past_the_limits_counts_as_unread() {
        let content = "0 0 5 5 re f";
        let group =
            format!("<< /Subtype /Form /BBox [0 0 5 5] /Group << /S /Transparency >> /Length {} >>\nstream\n{content}\nendstream", content.len());
        let page = PdfPage {
            resources:
                "/ExtGState << /Soft << /SMask << /S /Luminosity /G 5 0 R >> >> >> /XObject << /Scope << /ColorSpace << /Ink /DeviceRGB >> >> >>"
                    .into(),
            ..PdfPage::new(100.0, 100.0, "")
        };
        let pdf = Pdf::new(std::sync::Arc::new(pdf_with(&[page], &[&group], None))).unwrap();
        let page = &pdf.pages()[0];
        let parent = page.resources();
        let scope = parent.x_objects.get::<Dict<'_>>(b"Scope").unwrap();
        let resources = Resources::from_parent(scope.clone(), parent.clone());
        let painted = b"/Soft gs 0 0 5 5 re f";
        for most_masks in [true, false] {
            let mut ocgs = Ocgs::read(&pdf);
            let mut fonts = FontNames::new();
            let mut walk = walk_page(page, &mut ocgs, false, false, &mut fonts, 1024, Chunks::default());
            walk.walk_form(painted, parent, &scope, 1);
            let reading = walk.masks[0].clone();
            assert_eq!(walk.out.whole_nested_art.get(&NestedArt::Mask(reading.id)), Some(&true));
            if most_masks {
                walk.masks.resize(MAX_INKS, reading.clone());
            } else {
                walk.nested_image_reads.extend((0..).take(MAX_INKS).map(|glyph| ((NestedImageRead::Type3Procedure(glyph, 0), 0), 0)));
            }
            walk.walk_form(painted, &resources, &scope, 1);
            assert!(walk.out.missed_nested_image(Some(ImageScope::Mask(reading.id))), "most masks: {most_masks}");
        }
    }

    /// The page keeps ink changes past one chunk's limit only when there is free memory for them.
    #[test]
    fn ink_changes_past_one_chunk_need_memory() {
        let content = "/Spot cs 1 scn 10 10 10 10 re f /DeviceGray cs 0 sc 30 10 10 10 re f /Spot cs 1 scn 50 10 10 10 re f";
        let resources = "/ColorSpace << /Spot [/Separation /Harbor /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>";
        let page = PdfPage { resources: resources.into(), ..PdfPage::new(100.0, 100.0, content) };
        let pdf = Pdf::new(std::sync::Arc::new(pdf_with(&[page], &[], None))).unwrap();
        let read = |chunks, free| {
            with_free(Some(free), None, || {
                scan_page(
                    &pdf.pages()[0],
                    &mut Ocgs::read(&pdf),
                    false,
                    &mut FontNames::new(),
                    pdf.decode_limits().max_decoded_stream(),
                    Chunks::of(chunks, 1),
                )
                .map(|scan| scan.ink(Walked::Path(2), false, false).map(|names| names.to_vec()))
                .map_err(|why| why.to_string())
            })
        };
        let old = TEST_MAX_INK_CHANGES.replace(2);
        let (single, enough, short) = (read(1, 1 << 40), read(2, 1 << 40), read(2, 0));
        TEST_MAX_INK_CHANGES.set(old);
        assert_eq!(single, Ok(None));
        assert_eq!(enough, Ok(Some(vec![String::from("Harbor")])));
        assert!(short.unwrap_err().contains("not enough memory"));
    }
}
