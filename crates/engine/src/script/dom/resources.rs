//! The document resources of the script object model: swatches, color groups, spots, patterns,
//! symbols and symbol instances, graphic styles and brushes, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Swatches/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Swatch/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/SwatchGroups/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/SwatchGroup/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Spots/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Spot/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Patterns/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Pattern/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Symbols/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Symbol/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/SymbolItems/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/SymbolItem/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GraphicStyles/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/GraphicStyle/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Brushes/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Brush/> describe them.
//!
//! Every change runs the command the Swatches, Symbols, Graphic Styles or Brushes panel runs, so it
//! joins the run's transaction; a change that changes nothing runs no command.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - A resource object holds the run, the document and a slot of the run's [`Table`], which names
//!   the resource. Renaming it through the object model keeps the object; removing it, a rename or
//!   deletion that `vc.run` or `app.undo()` makes, or File › Revert leaves the object stale, and
//!   every member then throws `Stale Swatch` (`Stale Symbol`, and so on), also when a later
//!   resource takes the name.
//! - `swatches` lists the swatches in the Swatches panel's order: None, Registration, the other
//!   ungrouped swatches, then each color group's. `spots` lists Registration and the spot colors in
//!   the same order, and `gradients` the gradient swatches (the `gradients` module).
//!   `swatchGroups` lists the color groups only. The `patterns` module gives the rules of `patterns`
//!   and of a `PatternColor`.
//! - `swatches.add()` saves the current fill (a color, gradient or pattern) as a swatch, or black
//!   when the fill is None; `spots.add()` saves the current fill, in the document's color space
//!   unless it is Lab, or black when it is not a solid color, as a spot color.
//! - `swatches.getSelected()` gives the swatches selected in the Swatches panel when the script
//!   started, those of a selected color group included, in the order `swatches` lists them. A
//!   selected swatch the script renames is still listed, and one it deletes is not, also after
//!   `app.undo()` brings it back. The swatch the panel only lights for the current paint is not
//!   selected. The array is empty with nothing selected, for a document that was not the active one
//!   when the script started, and in a run without a window.
//! - None and Registration cannot be renamed, recolored, grouped or removed, and `removeAll()`
//!   keeps them. The Default Graphic Style cannot be renamed or removed, and
//!   `graphicStyles.removeAll()` keeps it.
//! - `SwatchGroup.remove()` deletes the group and its swatches; `removeAll()` deletes its swatches
//!   and keeps the group. A group holds solid colors only.
//! - A spot's color, set through `Spot.color` or `Swatch.color`, takes an RGB, CMYK or Lab color
//!   in a document of either color space, and the spot keeps that color space. The Spot page says
//!   a color in another space than the document's gives an error; `spots.add()` follows it, and a
//!   spot's color does not. A process swatch's `Swatch.color` stores an RGB color in a CMYK
//!   document as CMYK, through the profiles that document is assigned; given back the RGB color it
//!   already holds, the swatch stays as it is and no step is recorded. `colorType` reads `ColorModel.SPOT`, or
//!   `ColorModel.REGISTRATION` for Registration, and takes only that value. `spotKind` reads
//!   `SpotColorKind.SPOTCMYK` for a gray spot. `getInternalColor()` gives the components on the
//!   scale of the color classes (0 to 255 for RGB, 0 to 100 for CMYK and gray, L*a*b* as is).
//! - Assigning `Swatch.color` a `SpotColor` makes the swatch a tint swatch linked to that spot, also
//!   at a `tint` of 100. A `GradientColor` gives the swatch a copy of its gradient, and any color
//!   assigned to a swatch that holds a tint, a gradient or a pattern replaces it. A swatch that
//!   stops being a spot or global color unlinks the art that used it, which keeps its color.
//! - A `SpotColor` assigned to the `fillColor` or `strokeColor` of a path or of text links the paint
//!   to its `spot`, a Spot of the same document, at its `tint` (VectorCraft's own defaults: 100 from
//!   `new SpotColor()`, 0 for a color object without a `tint`);
//!   reading the paint back gives that `spot`. A paint linked to a global process swatch reads as
//!   a `SpotColor` without a `spot`, which does not name the swatch, so assigning it throws an
//!   error that says it is not available yet, with nothing changed.
//! - `symbols.add(art)` keeps the art where it is and does not make it an instance.
//!   `Symbol.remove()` and `symbols.removeAll()` turn the instances into plain art.
//! - `symbolItems.add(symbol)` puts the instance at the center of the first artboard, also in a
//!   layer's or group's `symbolItems`, where it goes on top of the layer's or group's contents.
//! - `applyTo` and `mergeTo` take one page item of the same document that can be edited;
//!   `Brush.applyTo` takes a path that is not a guide, a clipping path or a path in a compound path
//!   or compound shape, and runs no command when the path already draws the brush with no brush
//!   options and that brush is the current one.
//! - A name is 1 to 1024 bytes, not blank, with no control characters.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::swatch::{self, Swatch};
use vectorcraft_color::{Color, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::Shared;
use vectorcraft_js::{Data, HostClass, HostError, HostFunction, HostItem, HostMember, MemberInfo, Realm, RunError, host_ref};

use super::{
    Answer, CROSS_DOCUMENT, Described, Doc, Host, Item, Link, NOT_FOUND, arg, class, colors, command, command_value, current, data_size, doc_of,
    doc_ref, editable, find_doc, float, given, gradients, handle_of, item_of, item_ref, named, num, on_doc, page_items, patterns, returns, text,
    this_doc, typed, typename_of, whole, with_doc,
};
use crate::{DocState, Document, NodeId, NodeKind};

/// The longest resource name a script may give, in bytes.
pub const MAX_NAME_BYTES: usize = 1024;
/// The most resource objects one run may hold.
pub const MAX_SLOTS: usize = 100_000;

/// The most resource objects one run may hold: [`MAX_SLOTS`], or a test's own limit.
fn max_slots() -> usize {
    #[cfg(test)]
    if let Some(n) = crate::script::TEST_MAX_SLOTS.with(std::cell::Cell::get) {
        return n;
    }
    MAX_SLOTS
}

/// The kinds of resource object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::script) enum Kind {
    Swatch,
    Spot,
    Gradient,
    Group,
    Pattern,
    Symbol,
    Style,
    Brush,
}

impl Kind {
    fn class(self) -> &'static str {
        match self {
            Kind::Swatch => "Swatch",
            Kind::Spot => "Spot",
            Kind::Gradient => "Gradient",
            Kind::Group => "SwatchGroup",
            Kind::Pattern => "Pattern",
            Kind::Symbol => "Symbol",
            Kind::Style => "GraphicStyle",
            Kind::Brush => "Brush",
        }
    }

    fn collection(self) -> &'static str {
        match self {
            Kind::Swatch => "Swatches",
            Kind::Spot => "Spots",
            Kind::Gradient => "Gradients",
            Kind::Group => "SwatchGroups",
            Kind::Pattern => "Patterns",
            Kind::Symbol => "Symbols",
            Kind::Style => "GraphicStyles",
            Kind::Brush => "Brushes",
        }
    }

    /// The kinds that name the same records: a spot or a gradient is also a swatch.
    fn family(self) -> &'static [Kind] {
        match self {
            Kind::Swatch | Kind::Spot | Kind::Gradient => &[Kind::Swatch, Kind::Spot, Kind::Gradient],
            Kind::Group => &[Kind::Group],
            Kind::Pattern => &[Kind::Pattern],
            Kind::Symbol => &[Kind::Symbol],
            Kind::Style => &[Kind::Style],
            Kind::Brush => &[Kind::Brush],
        }
    }

    /// Whether the collection of this kind of swatch lists `w`.
    fn lists(self, w: &Swatch) -> bool {
        match self {
            Kind::Spot => is_spot(w),
            Kind::Gradient => matches!(w.paint, Paint::Gradient(_)),
            _ => true,
        }
    }

    pub(super) fn stale(self) -> HostError {
        HostError::Error(format!("Stale {}", self.class()))
    }
}

const KINDS: [Kind; 8] = [Kind::Swatch, Kind::Spot, Kind::Gradient, Kind::Group, Kind::Pattern, Kind::Symbol, Kind::Style, Kind::Brush];

/// The resources a run's objects name: each slot holds a document's uid, a kind and the
/// resource's name, or `None` once it was removed.
#[derive(Default)]
pub(super) struct Table {
    slots: Vec<(u64, Kind, Option<String>)>,
    /// For each document's uid, the slot of each kind and name it holds.
    index: HashMap<u64, HashMap<(Kind, String), usize>>,
    /// Each document as [`forget_removed`] last checked it.
    checked: HashMap<u64, Arc<Document>>,
    /// The revert count of each document whose slots the table holds, as it was when they were
    /// made: File › Revert leaves every object made before it stale.
    reverts: HashMap<u64, u64>,
    /// The names a collection read by index last listed, so reading every member by index lists
    /// them once ([`coll_at`]).
    listed: Option<Listed>,
    /// For the slot of each Gradient whose stops the run read, the id of each stop
    /// ([`Table::stop_ids`]).
    stops: HashMap<usize, Vec<u64>>,
    /// The last stop id given out.
    last_stop: u64,
}

/// The names of a collection: the document's uid, the kind, the document they were listed from
/// and the names.
type Listed = (u64, Kind, Arc<Document>, Rc<Vec<String>>);

impl Table {
    /// The document `uid` now has the revert count `reverts`: when it was reverted since its
    /// slots were made, they all go stale.
    fn see_reverts(&mut self, uid: u64, reverts: u64) {
        if self.reverts.insert(uid, reverts).is_some_and(|r| r != reverts) {
            if let Some(held) = self.index.remove(&uid) {
                for i in held.into_values() {
                    self.slots[i].2 = None;
                }
            }
            self.checked.remove(&uid);
        }
    }

    /// Marks every slot stale whose document is no longer open or was reverted since the slot
    /// was made, or whose resource `docs` no longer has. A document unchanged since the last check
    /// is skipped, and its slots are not visited. → how many slots and resource names it compared.
    fn forget(&mut self, docs: &[DocState]) -> u64 {
        let mut work = 0u64;
        for (uid, held) in &mut self.index {
            let st = docs.iter().find(|d| d.uid == *uid && self.reverts.get(uid).is_none_or(|r| *r == d.reverts));
            if let (Some(st), Some(seen)) = (st, self.checked.get(uid))
                && Arc::ptr_eq(seen, &st.doc)
            {
                continue;
            }
            work += held.len() as u64;
            let mut present: HashMap<Kind, HashSet<String>> = HashMap::new();
            let slots = &mut self.slots;
            held.retain(|(k, n), i| {
                let kept = st.is_some_and(|st| present.entry(*k).or_insert_with(|| names(&st.doc, *k).into_iter().collect()).contains(n));
                if !kept {
                    slots[*i].2 = None;
                }
                kept
            });
            work += present.iter().map(|(k, p)| scanned(st.map(|st| &*st.doc), *k, p.len())).sum::<u64>();
            match st {
                Some(st) => self.checked.insert(*uid, st.doc.clone()),
                None => self.checked.remove(uid),
            };
        }
        let (checked, reverts) = (&mut self.checked, &mut self.reverts);
        self.index.retain(|uid, held| {
            if held.is_empty() {
                checked.remove(uid);
                reverts.remove(uid);
            }
            !held.is_empty()
        });
        work
    }

    /// The slot of `name`, made when there is none.
    fn slot(&mut self, uid: u64, kind: Kind, name: &str) -> std::result::Result<usize, HostError> {
        if let Some(i) = self.index.get(&uid).and_then(|held| held.get(&(kind, name.to_string()))) {
            return Ok(*i);
        }
        let max = max_slots();
        if self.slots.len() >= max {
            return Err(HostError::Range(format!("a script may hold at most {max} swatches, symbols, styles and brushes")));
        }
        self.slots.push((uid, kind, Some(name.to_string())));
        self.index.entry(uid).or_default().insert((kind, name.to_string()), self.slots.len() - 1);
        Ok(self.slots.len() - 1)
    }

    /// The name slot `i` holds for `uid` and `kind`.
    fn name(&self, i: usize, uid: u64, kind: Kind) -> Option<&str> {
        match self.slots.get(i) {
            Some((u, k, Some(n))) if *u == uid && *k == kind => Some(n),
            _ => None,
        }
    }

    /// The resource `from` of the family of `kind` is now called `to`; objects that named `to`
    /// before go stale.
    fn rename(&mut self, uid: u64, kind: Kind, from: &str, to: &str) {
        self.remove(uid, kind, to);
        let Some(held) = self.index.get_mut(&uid) else { return };
        for k in kind.family() {
            if let Some(i) = held.remove(&(*k, from.to_string())) {
                self.slots[i].2 = Some(to.to_string());
                held.insert((*k, to.to_string()), i);
            }
        }
    }

    /// The resource `name` of the family of `kind` is gone.
    fn remove(&mut self, uid: u64, kind: Kind, name: &str) {
        let Some(held) = self.index.get_mut(&uid) else { return };
        for k in kind.family() {
            if let Some(i) = held.remove(&(*k, name.to_string())) {
                self.slots[i].2 = None;
            }
        }
    }

    /// The ids of the `count` stops of the Gradient of slot `slot`: new ones when it has none, as
    /// after a change that [`stops_changed`] lists, so that objects for the stops it had are stale.
    pub(super) fn stop_ids(&mut self, slot: usize, count: usize) -> Vec<u64> {
        if let Some(ids) = self.stops.get(&slot)
            && ids.len() == count
        {
            return ids.clone();
        }
        let ids: Vec<u64> = (0..count).map(|_| self.new_stop()).collect();
        self.stops.insert(slot, ids.clone());
        ids
    }

    /// Gives the stops of the Gradient of slot `slot` these ids.
    pub(super) fn keep_stop_ids(&mut self, slot: usize, ids: Vec<u64>) {
        self.stops.insert(slot, ids);
    }

    /// Applies what a command's step did to the resource `name` of the document `uid`.
    fn apply(&mut self, uid: u64, what: Gone, name: &str) {
        match what {
            Gone::Resource(kind) => self.remove_kind(uid, kind, name),
            Gone::Stops => {
                if let Some(slot) = self.index.get(&uid).and_then(|held| held.get(&(Kind::Gradient, name.to_string()))) {
                    self.stops.remove(slot);
                }
            }
        }
    }

    /// An id for a new gradient stop.
    pub(super) fn new_stop(&mut self) -> u64 {
        self.last_stop += 1;
        self.last_stop
    }

    /// The resource `name` of `kind` is gone: for a spot or gradient, its objects alone, since a
    /// swatch that stops being one is still a swatch; for any other kind its whole family.
    fn remove_kind(&mut self, uid: u64, kind: Kind, name: &str) {
        if !matches!(kind, Kind::Spot | Kind::Gradient) {
            return self.remove(uid, kind, name);
        }
        let Some(held) = self.index.get_mut(&uid) else { return };
        if let Some(i) = held.remove(&(kind, name.to_string())) {
            self.slots[i].2 = None;
        }
    }
}

/// What a step of a command did that leaves objects stale ([`gone`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::script) enum Gone {
    /// It removed or renamed a resource of this kind.
    Resource(Kind),
    /// It changed the stops of a gradient ([`stops_changed`]).
    Stops,
}

/// The gradient swatches of `d`, each with its gradient.
fn gradient_paints(d: &Document) -> impl Iterator<Item = (&str, &GradientPaint)> {
    swatches_in_order(d).filter_map(|(w, _)| if let Paint::Gradient(g) = &w.paint { Some((w.name.as_str(), &**g)) } else { None })
}

/// The gradient swatches `old` and `new` both have whose stops the step from `old` to `new`
/// changed, and how many stops and swatches were compared. The changes that follow the swatch a
/// stop is linked to do not count: the color of a stop that keeps its link and inks while the
/// document has a swatch for the link, the new name
/// in the link when the step renamed that swatch, which keeps its place in the panel's order, and
/// the end of the link, the color kept, when the step deleted it or made it a swatch that art does
/// not link to. With `relinked` the end of a link counts too: a merge into a swatch that art does
/// not link to can leave the same stops as deleting the spot does.
fn stops_changed(old: &Document, new: &Document, relinked: bool) -> (Vec<String>, u64) {
    // The first swatch of a name is the one the name stands for.
    let first = |d| {
        let mut by_name: HashMap<&str, &GradientPaint> = HashMap::new();
        gradient_paints(d).for_each(|(n, g)| _ = by_name.entry(n).or_insert(g));
        by_name
    };
    let (was, now) = (first(old), first(new));
    let mut work: usize = was.values().chain(now.values()).map(|g| g.gradient.stops.len()).sum();
    let changed: Vec<_> = now.into_iter().filter_map(|(n, b)| was.get(n).filter(|a| **a != b).map(|a| (n, *a, b))).collect();
    if changed.is_empty() {
        return (Vec::new(), work as u64);
    }
    // Each swatch art can link to, with its place in the panel's order.
    let linkable = |d| {
        let places = swatches_in_order(d).enumerate().filter(|(_, (w, _))| w.global || w.spot);
        places.map(|(i, (w, _))| (w.name.as_str(), i)).collect::<HashMap<&str, usize>>()
    };
    let (before, after) = (linkable(old), linkable(new));
    work += before.len() + after.len();
    let ended = |n: &str| before.contains_key(n) && !after.contains_key(n);
    let renamed = |from: &str, to: &str| ended(from) && !before.contains_key(to) && before.get(from) == after.get(to);
    let follows = |a: &GradientStop, b: &GradientStop| match (a.swatch.as_deref(), b.swatch.as_deref()) {
        // A link to no swatch, before and after, has no color to follow.
        (Some(from), Some(to)) => {
            let recolored = a.color == b.color || before.contains_key(from) || after.contains_key(to);
            recolored && (a.tint, a.plates) == (b.tint, b.plates) && (from == to || renamed(from, to))
        }
        (Some(from), None) => !relinked && a.color == b.color && ended(from),
        _ => false,
    };
    let same =
        |a: &GradientStop, b: &GradientStop| a == b || ((a.offset, a.opacity, a.midpoint) == (b.offset, b.opacity, b.midpoint) && follows(a, b));
    let mut out = Vec::new();
    for (name, a, b) in changed {
        let (a, b) = (gradients::listed_stops(a).0, gradients::listed_stops(b).0);
        if a.len() != b.len() || !a.iter().zip(&b).all(|(a, b)| same(a, b)) {
            out.push(name.to_string());
        }
    }
    (out, work as u64)
}

/// The swatches, spots, gradients, color groups, patterns, symbols, graphic styles and brushes `old`
/// has and `new` does not, each with its kind, the gradients whose stops changed ([`stops_changed`]),
/// and how many names and stops were compared. Only the lists that changed are compared. A swatch that
/// stops being a spot or a gradient is listed as that alone. `relinked` tells that the step was a
/// `swatch.merge`, an undo or a redo.
pub(in crate::script) fn gone(old: &Document, new: &Document, relinked: bool) -> (Vec<(Gone, String)>, u64) {
    let changed = |kind: Kind| match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient => {
            !Shared::ptr_eq(&old.swatches, &new.swatches) || !Shared::ptr_eq(&old.swatch_groups, &new.swatch_groups)
        }
        Kind::Group => !Shared::ptr_eq(&old.swatch_groups, &new.swatch_groups),
        Kind::Pattern => old.patterns.len() != new.patterns.len() || old.patterns.iter().zip(&new.patterns).any(|(a, b)| a.name != b.name),
        Kind::Symbol => old.symbols.len() != new.symbols.len() || old.symbols.iter().zip(&new.symbols).any(|(a, b)| a.name != b.name),
        Kind::Style => !Shared::ptr_eq(&old.graphic_styles, &new.graphic_styles),
        Kind::Brush => {
            !Shared::ptr_eq(&old.unknown, &new.unknown) && old.unknown.get(vectorcraft_brush::DOC_KEY) != new.unknown.get(vectorcraft_brush::DOC_KEY)
        }
    };
    let mut out = Vec::new();
    // Telling whether the pattern and symbol names changed compares them one by one.
    let mut work = (old.patterns.len().min(new.patterns.len()) + old.symbols.len().min(new.symbols.len())) as u64;
    for kind in KINDS.into_iter().filter(|k| changed(*k)) {
        let now: HashSet<String> = names(new, kind).into_iter().collect();
        let was = names(old, kind);
        work += scanned(Some(new), kind, now.len()) + scanned(Some(old), kind, was.len());
        out.extend(was.into_iter().filter(|n| !now.contains(n)).map(|n| (Gone::Resource(kind), n)));
    }
    if changed(Kind::Gradient) {
        let (stops, compared) = stops_changed(old, new, relinked);
        work += compared;
        out.extend(stops.into_iter().map(|n| (Gone::Stops, n)));
    }
    (out, work)
}

/// Whether the run holds any swatch, pattern, symbol, style or brush object, so that the steps of a batch
/// need to note what they remove ([`gone`]).
pub(in crate::script) fn held(h: &Host) -> bool {
    !h.dom.resources.borrow().index.is_empty()
}

/// After a `vc.run` command: the objects whose resource a command removed or renamed go stale,
/// including a resource a step of a batch removed or renamed and a later step made again under
/// its name. The slots and names the check compares are charged to the run.
pub(super) fn forget_removed(h: &Host) -> std::result::Result<(), HostError> {
    let (gone, scanned) = std::mem::take(&mut *h.dom.resources_gone.borrow_mut());
    let work = {
        let s = h.session.borrow();
        let mut table = h.dom.resources.borrow_mut();
        for (uid, what, name) in &gone {
            table.apply(*uid, *what, name);
        }
        table.forget(s.documents()) + gone.len() as u64 + scanned
    };
    if work > 0 {
        h.charge_call(work)?;
    }
    Ok(())
}

/// The objects whose resource a kept command removed or renamed go stale, and the objects for the
/// stops of a gradient whose stops it changed: after an `app.undo()` that removes a swatch, for
/// one, a later swatch given its name is not theirs. The object model applies these before it looks
/// up an object and before each change it makes as one step.
pub(super) fn settle_removed(h: &Host) {
    let gone = std::mem::take(&mut h.dom.resources_gone.borrow_mut().0);
    if gone.is_empty() {
        return;
    }
    let mut table = h.dom.resources.borrow_mut();
    for (uid, what, name) in &gone {
        table.apply(*uid, *what, name);
    }
}

/// [`settle_removed`], and the objects of the document `uid` made before it was last reverted go
/// stale.
fn settle(h: &Host, uid: u64) {
    settle_removed(h);
    let reverts = h.session.borrow().documents().iter().find(|st| st.uid == uid).map(|st| st.reverts);
    if let Some(reverts) = reverts {
        h.dom.resources.borrow_mut().see_reverts(uid, reverts);
    }
}

type Kfn = fn(&Host, Kind, &[Data]) -> Answer;

fn kfunction(link: &Link, kind: Kind, f: Kfn) -> HostFunction {
    let l = link.clone();
    Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        h.charge_call(16 + a.iter().map(data_size).sum::<u64>())?;
        f(&h, kind, &a)
    })
}

fn kget(l: &Link, kind: Kind, f: Kfn) -> HostMember {
    HostMember::Get(kfunction(l, kind, f))
}

fn kproperty(l: &Link, kind: Kind, g: Kfn, s: Kfn) -> HostMember {
    HostMember::Property { get: kfunction(l, kind, g), set: kfunction(l, kind, s) }
}

fn kmethod(l: &Link, kind: Kind, f: Kfn) -> HostMember {
    HostMember::Method(kfunction(l, kind, f))
}

/// A name a script gave: a string of 1 to [`MAX_NAME_BYTES`] bytes, not blank, without control
/// characters.
fn name_arg(d: &Data, what: &str) -> std::result::Result<String, HostError> {
    let Data::String(s) = d else { return Err(HostError::Type(format!("{what} must be a string"))) };
    if s.len() > MAX_NAME_BYTES {
        return Err(HostError::Range(format!("{what} is longer than {MAX_NAME_BYTES} bytes")));
    }
    if s.chars().any(char::is_control) {
        return Err(HostError::Range(format!("{what} cannot hold control characters")));
    }
    if s.trim().is_empty() {
        return Err(HostError::Range(format!("{what} cannot be empty")));
    }
    Ok(s.clone())
}

// ---- reading the records ----

/// The swatches in panel order, each with its color group.
fn swatches_in_order(d: &Document) -> impl Iterator<Item = (&Swatch, Option<&str>)> {
    let none = d.swatches.iter().take_while(|w| w.paint.is_none()).count();
    let (specials, rest) = d.swatches.split_at(none);
    let ungrouped = specials.iter().chain([swatch::registration()]).chain(rest).map(|w| (w, None));
    let grouped = d.swatch_groups.iter().flat_map(|g| g.swatches.iter().map(|w| (w, Some(g.name.as_str()))));
    ungrouped.chain(grouped)
}

/// The swatch `name`, looked up in panel order; the lookup stops at the match.
fn find_swatch<'a>(d: &'a Document, name: &str) -> Option<(&'a Swatch, Option<&'a str>)> {
    swatches_in_order(d).find(|(w, _)| w.name == name)
}

/// The swatches the collection of `kind` lists, in panel order. Several swatches can have one name
/// in an opened file, and the name finds the first, so a spot or gradient whose name finds a swatch
/// of another kind is not listed.
fn listed_swatches(d: &Document, kind: Kind) -> impl Iterator<Item = &Swatch> {
    let mut found: HashMap<&str, bool> = HashMap::new();
    swatches_in_order(d).map(|(w, _)| w).filter(move |w| *found.entry(w.name.as_str()).or_insert_with(|| kind.lists(w)) && kind.lists(w))
}

/// Whether `spots` lists `w`: a spot color, or Registration.
fn is_spot(w: &Swatch) -> bool {
    w.spot || w.name == swatch::REGISTRATION
}

/// The names of the resources of `kind` in `d`, in their panel's order.
fn names(d: &Document, kind: Kind) -> Vec<String> {
    match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient => listed_swatches(d, kind).map(|w| w.name.clone()).collect(),
        Kind::Group => d.swatch_groups.iter().map(|g| g.name.clone()).collect(),
        Kind::Pattern => d.patterns.iter().map(|p| p.name.clone()).collect(),
        Kind::Symbol => d.listed_symbols().map(|s| s.name.clone()).collect(),
        Kind::Style => d.graphic_styles.iter().map(|g| g.name.clone()).collect(),
        Kind::Brush => vectorcraft_brush::library(d).into_iter().map(|b| b.name).collect(),
    }
}

/// Whether `d` has the resource `name` of `kind`.
fn exists(d: &Document, kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient => find_swatch(d, name).is_some_and(|(w, _)| kind.lists(w)),
        Kind::Group => d.swatch_groups.iter().any(|g| g.name == name),
        Kind::Pattern => d.pattern(name).is_some(),
        Kind::Symbol => d.symbols.iter().any(|s| s.name == name) && d.variant_base(name).is_none(),
        Kind::Style => d.graphic_style(name).is_some(),
        Kind::Brush => vectorcraft_brush::find(d, name).is_some(),
    }
}

/// The object for the resource `name` of `kind` in the document `uid`.
fn resource_ref(h: &Host, uid: u64, kind: Kind, name: &str) -> Answer {
    settle(h, uid);
    let slot = h.dom.resources.borrow_mut().slot(uid, kind, name)?;
    Ok(host_ref(kind.class(), &[float(h.run), float(uid), float(slot as u64)]))
}

/// A resource an object names: its document, its name now and its slot in the [`Table`].
pub(super) struct Res {
    pub(super) doc: Doc,
    pub(super) name: String,
    pub(super) slot: usize,
}

/// The resource `d` names, which must be an object of `kind` that is not stale.
fn resource_of(h: &Host, d: &Data, kind: Kind) -> std::result::Result<Res, HostError> {
    let Some(handle) = handle_of(d, kind.class()) else { return Err(HostError::Type(format!("this is not a {}", kind.class()))) };
    let &[run, uid, slot] = handle.as_slice() else { return Err(HostError::Type(format!("this is not a {}", kind.class()))) };
    resource_at(h, kind, [run, uid, slot])
}

/// The resource of `kind` that the handle of its object names, unless it is stale.
pub(super) fn resource_at(h: &Host, kind: Kind, [run, uid, slot]: [f64; 3]) -> std::result::Result<Res, HostError> {
    let doc = find_doc(h, run, uid).ok_or_else(|| kind.stale())?;
    settle(h, doc.uid);
    let slot = whole(slot).and_then(|s| usize::try_from(s).ok()).ok_or_else(|| kind.stale())?;
    let name = h.dom.resources.borrow().name(slot, doc.uid, kind).map(str::to_string).ok_or_else(|| kind.stale())?;
    if !with_doc(h, doc, |_, st| exists(&st.doc, kind, &name)) {
        return Err(kind.stale());
    }
    Ok(Res { doc, name, slot })
}

pub(super) fn this_res(h: &Host, a: &[Data], kind: Kind) -> std::result::Result<Res, HostError> {
    resource_of(h, arg(a, 0), kind)
}

/// Runs `id` with `params` on the document `doc`, its selection kept.
pub(super) fn run_on(h: &Host, doc: Doc, id: &str, params: &Value) -> Answer {
    on_doc(h, doc.uid, true, |h| command(h, id, params))
}

/// Runs `id` with `params` on the document `doc`, its selection kept, and gives the object for the
/// resource of `kind` the command made, named by the `name` of its result. The command and the
/// object succeed or fail together: when the run holds as many objects as it may, the new resource
/// is not kept.
fn create(h: &Host, doc: Doc, kind: Kind, id: &str, params: &Value) -> Answer {
    on_doc(h, doc.uid, true, |h| {
        let r = command(h, id, params)?;
        let name = result_name(&r, "name")?;
        resource_ref(h, doc.uid, kind, &name)
    })
}

/// The string `key` of a command's result.
fn result_name(r: &Data, key: &str) -> std::result::Result<String, HostError> {
    match r {
        Data::Object(o) => o.iter().find(|(k, _)| k == key).and_then(|(_, v)| if let Data::String(s) = v { Some(s.clone()) } else { None }),
        _ => None,
    }
    .ok_or_else(|| HostError::Error("the command gave no name".into()))
}

// ---- the collections ----

fn coll_doc(h: &Host, a: &[Data], kind: Kind) -> std::result::Result<Doc, HostError> {
    doc_of(h, arg(a, 0), kind.collection())
}

/// The names of the collection `this`, charged to the run.
fn coll_names(h: &Host, a: &[Data], kind: Kind) -> std::result::Result<(Doc, Vec<String>), HostError> {
    let doc = coll_doc(h, a, kind)?;
    let (list, work) = with_doc(h, doc, |_, st| {
        let list = names(&st.doc, kind);
        let work = scanned(Some(&st.doc), kind, list.len());
        (list, work)
    });
    h.charge_call(work)?;
    Ok((doc, list))
}

/// How many records listing the `found` names of `kind` in `d` looked at: every swatch for the
/// spots and gradients, which are picked out of the swatches, and the names themselves otherwise.
fn scanned(d: Option<&Document>, kind: Kind, found: usize) -> u64 {
    let n = match (kind, d) {
        (Kind::Spot | Kind::Gradient, Some(d)) => swatches_in_order(d).count().max(found),
        _ => found,
    };
    n as u64
}

fn coll_length(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    Ok(num(float(coll_names(h, a, kind)?.1.len() as u64)))
}

fn coll_parent(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    Ok(doc_ref(h, doc.uid))
}

/// The names of the collection `this`, listed again only when its document changed since the last
/// index read listed them, so that reading every member by index lists the collection once. A new
/// listing is charged to the run as [`coll_names`] charges it.
fn coll_listed(h: &Host, a: &[Data], kind: Kind) -> std::result::Result<(Doc, Rc<Vec<String>>), HostError> {
    let doc = coll_doc(h, a, kind)?;
    let kept = with_doc(h, doc, |_, st| {
        let t = h.dom.resources.borrow();
        t.listed.as_ref().filter(|(uid, k, d, _)| *uid == doc.uid && *k == kind && Arc::ptr_eq(d, &st.doc)).map(|l| l.3.clone())
    });
    if let Some(list) = kept {
        return Ok((doc, list));
    }
    let (list, work, now) = with_doc(h, doc, |_, st| {
        let list = names(&st.doc, kind);
        let work = scanned(Some(&st.doc), kind, list.len());
        (Rc::new(list), work, st.doc.clone())
    });
    h.charge_call(work)?;
    h.dom.resources.borrow_mut().listed = Some((doc.uid, kind, now, list.clone()));
    Ok((doc, list))
}

fn coll_at(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let (doc, list) = coll_listed(h, a, kind)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = whole(*n).and_then(|i| usize::try_from(i).ok()) else { return Ok(Data::Undefined) };
    match list.get(i) {
        Some(name) => resource_ref(h, doc.uid, kind, name),
        None => Ok(Data::Undefined),
    }
}

fn coll_by_name(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    let (doc, list) = coll_names(h, a, kind)?;
    if !list.iter().any(|n| n == name) {
        return Err(HostError::Error(NOT_FOUND.into()));
    }
    resource_ref(h, doc.uid, kind, name)
}

fn coll_index(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    match arg(a, 1) {
        Data::String(_) => coll_by_name(h, kind, a),
        Data::Number(_) => match coll_at(h, kind, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `collection[key]`: a position, or a name as `getByName` reads it.
fn coll_key(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    super::at_key(a, |a| coll_at(h, kind, a), |a| coll_by_name(h, kind, a))
}

/// The names `removeAll()` deletes from the collection of `kind`.
fn removable(d: &Document, kind: Kind) -> Vec<String> {
    match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient => listed_swatches(d, kind).filter(|w| !w.is_reserved()).map(|w| w.name.clone()).collect(),
        Kind::Style => d.graphic_styles.iter().filter(|g| g.name != crate::doc::DEFAULT_GRAPHIC_STYLE).map(|g| g.name.clone()).collect(),
        _ => names(d, kind),
    }
}

/// `removeAll()`: deletes the collection's members in one command.
fn coll_remove_all(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    let (list, members, visited) = with_doc(h, doc, |_, st| {
        let list = removable(&st.doc, kind);
        let members: Vec<String> = match kind {
            Kind::Group => st.doc.swatch_groups.iter().flat_map(|g| g.swatches.iter().map(|w| w.name.clone())).collect(),
            Kind::Pattern => pattern_swatches(&st.doc, &list),
            _ => Vec::new(),
        };
        // Picking out the names looks at every swatch for the swatches, spots, gradients and
        // patterns, and at every style for the graphic styles.
        let visited = match kind {
            Kind::Swatch | Kind::Spot | Kind::Gradient => swatches_in_order(&st.doc).count(),
            Kind::Pattern => list.len() + swatches_in_order(&st.doc).count(),
            Kind::Style => st.doc.graphic_styles.len(),
            _ => list.len(),
        };
        (list, members, visited)
    });
    // The records looked at, and each resource the command deletes, the swatches of a group or a
    // pattern included.
    h.charge_call(visited as u64 + 16 * (list.len() + members.len()) as u64)?;
    if list.is_empty() {
        return Ok(Data::Undefined);
    }
    let (id, params) = match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient | Kind::Group => ("swatch.delete", json!({"names": list, "unlink": true})),
        Kind::Pattern => ("pattern.delete", json!({"names": list})),
        Kind::Symbol => ("symbol.delete", json!({"names": list})),
        Kind::Style => ("graphicStyle.delete", json!({"names": list})),
        Kind::Brush => return Err(HostError::Error("Brushes.removeAll is not available".into())),
    };
    run_on(h, doc, id, &params)?;
    let mut t = h.dom.resources.borrow_mut();
    for n in &list {
        t.remove(doc.uid, kind, n);
    }
    for n in &members {
        t.remove(doc.uid, Kind::Swatch, n);
    }
    Ok(Data::Undefined)
}

/// The current fill when it is a solid color.
fn current_solid(h: &Host) -> Option<Color> {
    let s = h.session.borrow();
    match s.new_art().fill_paint() {
        Paint::Solid { color, .. } => Some(color),
        _ => None,
    }
}

/// `swatches.add()`: the current fill (a color, gradient or pattern) as a new swatch, or black when
/// the fill is None.
fn swatches_add(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    let none = h.session.borrow().new_art().fill_paint().is_none();
    let params = if none { json!({"color": colors::param(&Color::BLACK)}) } else { json!({}) };
    create(h, doc, Kind::Swatch, "swatch.new", &params)
}

/// `swatches.getSelected()`: the document's swatches the Swatches panel has selected
/// ([`DocState::selected_swatches`]), in the order `swatches` lists them.
fn swatches_selected(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    let (list, visited) = with_doc(h, doc, |_, st| {
        let mut left: HashSet<&str> = st.selected_swatches.iter().map(String::as_str).collect();
        if left.is_empty() {
            return (Vec::new(), 0);
        }
        let list: Vec<String> = swatches_in_order(&st.doc).filter(|(w, _)| left.remove(w.name.as_str())).map(|(w, _)| w.name.clone()).collect();
        (list, swatches_in_order(&st.doc).count())
    });
    h.charge_call(visited as u64 + 16 * list.len() as u64)?;
    list.iter().map(|n| resource_ref(h, doc.uid, kind, n)).collect::<std::result::Result<Vec<_>, _>>().map(Data::Array)
}

/// `gradients.add()`: a new linear gradient from white to black, as a swatch.
fn gradients_add(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    create(h, doc, Kind::Gradient, "swatch.new", &gradients::default_paint())
}

/// Black in the color space of `doc`.
fn black_in(h: &Host, doc: Doc) -> Color {
    if is_cmyk(h, doc) { Color::cmyk(0.0, 0.0, 0.0, 1.0) } else { Color::BLACK }
}

/// Whether the document `doc` is in CMYK.
pub(super) fn is_cmyk(h: &Host, doc: Doc) -> bool {
    with_doc(h, doc, |_, st| st.doc.color_mode == crate::doc::ColorMode::Cmyk)
}

/// Whether `color` may be a spot's color in a document that is in CMYK (`cmyk`) or RGB: a color of
/// that space, or Lab.
fn fits_spot(cmyk: bool, color: Color) -> bool {
    matches!(color, Color::Lab { .. }) || matches!((cmyk, color), (true, Color::Cmyk { .. }) | (false, Color::Rgb { .. }))
}

/// `spots.add()`: the current fill, or black, as a new spot color. A color that is neither Lab nor
/// in the document's color space is converted to that space with `swatch.new`'s `mode`.
fn spots_add(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    let color = current_solid(h).unwrap_or_else(|| black_in(h, doc));
    let cmyk = is_cmyk(h, doc);
    let mut params = json!({"color": colors::param(&color), "spot": true});
    if !fits_spot(cmyk, color) {
        params["mode"] = json!(if cmyk { "cmyk" } else { "rgb" });
    }
    create(h, doc, Kind::Spot, "swatch.new", &params)
}

/// `swatchGroups.add()`: a new, empty color group.
fn groups_add(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    create(h, doc, Kind::Group, "swatch.newGroup", &json!({}))
}

/// `patterns.add()`: a new pattern with no art, and its swatch.
fn patterns_add(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    create(h, doc, Kind::Pattern, "pattern.new", &json!({}))
}

/// The names whose swatch, grouped or not, holds one of the patterns `patterns`. A name finds its
/// first swatch, so a later one of the name does not count.
fn pattern_swatches(d: &Document, patterns: &[String]) -> Vec<String> {
    let patterns: HashSet<&str> = patterns.iter().map(String::as_str).collect();
    let holds = |w: &Swatch| matches!(&w.paint, Paint::Pattern { pattern, .. } if patterns.contains(pattern.as_str()));
    let mut seen: HashSet<&str> = HashSet::new();
    swatches_in_order(d).filter(|(w, _)| seen.insert(w.name.as_str()) && holds(w)).map(|(w, _)| w.name.clone()).collect()
}

/// The registration point index of a `SymbolRegistrationPoint` value, 4 (the center) when left out.
fn registration(d: &Data) -> std::result::Result<u8, HostError> {
    let Some(d) = given(d) else { return Ok(4) };
    let Data::String(s) = d else { return Err(HostError::Type("registrationPoint must be a SymbolRegistrationPoint value".into())) };
    let at = REGISTRATION.iter().position(|r| s.strip_prefix("SymbolRegistrationPoint.") == Some(*r));
    at.and_then(|i| u8::try_from(i).ok()).ok_or_else(|| HostError::Type("registrationPoint must be a SymbolRegistrationPoint value".into()))
}

/// `SymbolRegistrationPoint`, in the order of the 9-point grid `symbol.new` takes.
const REGISTRATION: [&str; 9] = [
    "SYMBOLTOPLEFTPOINT",
    "SYMBOLTOPMIDDLEPOINT",
    "SYMBOLTOPRIGHTPOINT",
    "SYMBOLMIDDLELEFTPOINT",
    "SYMBOLCENTERPOINT",
    "SYMBOLMIDDLERIGHTPOINT",
    "SYMBOLBOTTOMLEFTPOINT",
    "SYMBOLBOTTOMMIDDLEPOINT",
    "SYMBOLBOTTOMRIGHTPOINT",
];

/// The page item `d` names, which must be in the document `doc`.
fn same_doc_item(h: &Host, doc: Doc, d: &Data) -> std::result::Result<Item, HostError> {
    let item = item_of(h, d)?;
    if item.doc.uid != doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    Ok(item)
}

/// `symbols.add(sourceArt, registrationPoint?)`: a symbol made from a copy of `sourceArt`, which
/// stays as it is.
fn symbols_add(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = coll_doc(h, a, kind)?;
    if matches!(arg(a, 1), Data::Undefined) {
        return Err(HostError::Type("symbols.add needs the source art".into()));
    }
    let item = same_doc_item(h, doc, arg(a, 1))?;
    let reg = registration(arg(a, 2))?;
    create(h, doc, Kind::Symbol, "symbol.new", &json!({"ids": [item.id.0], "keepArt": true, "registration": reg}))
}

// ---- Swatch and Spot ----

fn res_name(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    Ok(text(this_res(h, a, kind)?.name))
}

fn res_typename(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    this_res(h, a, kind)?;
    Ok(text(kind.class()))
}

fn res_parent(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    Ok(doc_ref(h, r.doc.uid))
}

fn reserved(name: &str) -> HostError {
    HostError::Error(format!("{name} is built in and cannot change"))
}

/// The swatch `r` names, cloned.
fn swatch_now(h: &Host, r: &Res, kind: Kind) -> std::result::Result<Swatch, HostError> {
    with_doc(h, r.doc, |_, st| find_swatch(&st.doc, &r.name).map(|(w, _)| w.clone())).ok_or_else(|| kind.stale())
}

/// Renames the resource `this` names with the command of its kind.
fn res_set_name(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let given = name_arg(arg(a, 1), "name")?;
    let new = given.trim().to_string();
    let r = this_res(h, a, kind)?;
    // A style from a library can have spaces around its name; its own name given back keeps them.
    if new == r.name || (kind == Kind::Style && given == r.name) {
        return Ok(Data::Undefined);
    }
    let (id, params, key) = match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient => {
            if swatch_now(h, &r, kind)?.is_reserved() {
                return Err(reserved(&r.name));
            }
            ("swatch.edit", json!({"name": r.name, "newName": new}), "name")
        }
        Kind::Group => ("swatch.renameGroup", json!({"group": r.name, "name": new}), "name"),
        Kind::Pattern => ("pattern.options", json!({"name": r.name, "newName": new}), "name"),
        Kind::Symbol => ("symbol.options", json!({"name": r.name, "newName": new}), "name"),
        Kind::Style if r.name == crate::doc::DEFAULT_GRAPHIC_STYLE => return Err(reserved(&r.name)),
        Kind::Style => ("graphicStyle.rename", json!({"name": r.name, "to": new}), "name"),
        Kind::Brush => return Err(HostError::Error("Brush.name is read-only".into())),
    };
    // Swatches, spots and color groups share one set of names, which a pattern renamed with its
    // swatch takes a name of too.
    let own_swatch = kind == Kind::Pattern && with_doc(h, r.doc, |_, st| pattern_swatches(&st.doc, std::slice::from_ref(&r.name)).contains(&r.name));
    let (taken, what) = with_doc(h, r.doc, |_, st| {
        let swatch_name = || (exists(&st.doc, Kind::Swatch, &new) || exists(&st.doc, Kind::Group, &new), "a swatch or color group");
        match kind {
            Kind::Swatch | Kind::Spot | Kind::Gradient | Kind::Group => swatch_name(),
            Kind::Pattern if own_swatch && !exists(&st.doc, kind, &new) => swatch_name(),
            Kind::Pattern => (exists(&st.doc, kind, &new), "a Pattern"),
            _ => (exists(&st.doc, kind, &new), if kind == Kind::Symbol { "a Symbol" } else { "a GraphicStyle" }),
        }
    });
    if taken {
        return Err(HostError::Error(format!("{what} named {new} already exists")));
    }
    let out = run_on(h, r.doc, id, &params)?;
    let to = result_name(&out, key)?;
    let mut t = h.dom.resources.borrow_mut();
    t.rename(r.doc.uid, kind, &r.name, &to);
    if own_swatch {
        t.rename(r.doc.uid, Kind::Swatch, &r.name, &to);
    }
    Ok(Data::Undefined)
}

/// Deletes the resource `this` names with the command of its kind.
fn res_remove(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    let mut members = Vec::new();
    let (id, params) = match kind {
        Kind::Swatch | Kind::Spot | Kind::Gradient => {
            if swatch_now(h, &r, kind)?.is_reserved() {
                return Err(reserved(&r.name));
            }
            ("swatch.delete", json!({"name": r.name, "unlink": true}))
        }
        Kind::Group => {
            members = group_members(h, &r);
            ("swatch.delete", json!({"name": r.name, "unlink": true}))
        }
        Kind::Pattern => {
            members = with_doc(h, r.doc, |_, st| pattern_swatches(&st.doc, std::slice::from_ref(&r.name)));
            ("pattern.delete", json!({"name": r.name}))
        }
        Kind::Symbol => ("symbol.delete", json!({"name": r.name})),
        Kind::Style if r.name == crate::doc::DEFAULT_GRAPHIC_STYLE => return Err(reserved(&r.name)),
        Kind::Style => ("graphicStyle.delete", json!({"name": r.name})),
        Kind::Brush => return Err(HostError::Error("Brush.remove is not available".into())),
    };
    run_on(h, r.doc, id, &params)?;
    let mut t = h.dom.resources.borrow_mut();
    t.remove(r.doc.uid, kind, &r.name);
    for m in &members {
        t.remove(r.doc.uid, Kind::Swatch, m);
    }
    Ok(Data::Undefined)
}

/// `Swatch.color`: a new color object. A spot swatch or Registration gives a `SpotColor` of that
/// Spot at 100%, a tint of a spot a `SpotColor` of that spot at the tint, and a gradient swatch a
/// `GradientColor` of its Gradient.
fn swatch_color(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    let w = swatch_now(h, &r, kind)?;
    if Kind::Gradient.lists(&w) {
        let gradient = resource_ref(h, r.doc.uid, Kind::Gradient, &w.name)?;
        return Ok(Data::Object(vec![("typename".into(), text("GradientColor")), ("gradient".into(), gradient)]));
    }
    if is_spot(&w) && w.tint_of().is_none() {
        let spot = resource_ref(h, r.doc.uid, Kind::Spot, &w.name)?;
        return Ok(Data::Object(vec![("typename".into(), text("SpotColor")), ("spot".into(), spot), ("tint".into(), num(100.0))]));
    }
    paint_color(h, r.doc, &w.paint)
}

/// What reading `paint` in the document `doc` gives: a new color object, whose `spot` names the
/// Spot, whose `gradient` names the Gradient that `paint` is linked to and whose `pattern` names the
/// Pattern it draws.
pub(super) fn paint_color(h: &Host, doc: Doc, paint: &Paint) -> Answer {
    paint_color_about(h, doc, paint, None)
}

/// [`paint_color`] for the paint of a character or paragraph style of `doc`, whose pattern lies in
/// the type that uses the style.
pub(super) fn style_color(h: &Host, doc: Doc, paint: &Paint) -> Answer {
    paint_color_about(h, doc, paint, Some(patterns::TYPE_ORIGIN))
}

/// [`paint_color`], a pattern's `matrix` about `o`, or about the document's origin when it is `None`.
fn paint_color_about(h: &Host, doc: Doc, paint: &Paint, o: Option<Point>) -> Answer {
    if let Paint::Pattern { pattern, xf } = paint {
        let held = with_doc(h, doc, |_, st| exists(&st.doc, Kind::Pattern, pattern));
        let pattern = if held { resource_ref(h, doc.uid, Kind::Pattern, pattern)? } else { Data::Null };
        let o = o.map_or_else(|| patterns::origin(h, doc), Ok)?;
        return patterns::read_color(pattern, *xf, o);
    }
    let color = colors::of_paint(paint);
    let link = match paint {
        Paint::Solid { swatch: Some(base), .. } => Some(("spot", Kind::Spot, base)),
        Paint::Gradient(g) => g.swatch.as_ref().map(|name| ("gradient", Kind::Gradient, name)),
        _ => None,
    };
    let link = link.filter(|(_, kind, name)| with_doc(h, doc, |_, st| exists(&st.doc, *kind, name)));
    match (color, link) {
        (Data::Object(mut o), Some((key, kind, name))) => {
            o.retain(|(k, _)| k != key);
            o.insert(1, (key.into(), resource_ref(h, doc.uid, kind, name)?));
            Ok(Data::Object(o))
        }
        (color, _) => Ok(color),
    }
}

/// The name of the Spot that the `spot` of a `SpotColor` assigned to an object of the document `doc`
/// names. A `SpotColor` without a `spot`, as a color linked to a global process swatch reads,
/// throws: it does not name the swatch it was read from.
pub(super) fn assigned_spot(h: &Host, spot: &Data, doc: Doc) -> std::result::Result<String, HostError> {
    if matches!(spot, Data::Undefined) {
        return Err(HostError::Error("SpotColor.spot must be a Spot; a color read from a global process swatch cannot be assigned yet".into()));
    }
    if handle_of(spot, Kind::Spot.class()).is_none() {
        return Err(HostError::Type("SpotColor.spot must be a Spot".into()));
    }
    let r = resource_of(h, spot, Kind::Spot)?;
    if r.doc.uid != doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    Ok(r.name)
}

/// The name of the Gradient that the `gradient` of a `GradientColor` assigned to an object of the
/// document `doc` names, or `None` for a `GradientColor` that was given none, which stands for the
/// default gradient. The null `gradient` of a color read from a paint that no Gradient of the
/// document holds throws, so that assigning it back does not replace the paint.
pub(super) fn assigned_gradient(h: &Host, gradient: &Data, doc: Doc) -> std::result::Result<Option<String>, HostError> {
    match gradient {
        Data::Undefined => return Ok(None),
        Data::Null => return Err(HostError::Error("GradientColor.gradient is null; give it a Gradient of the document".into())),
        d if handle_of(d, Kind::Gradient.class()).is_none() => {
            return Err(HostError::Type("GradientColor.gradient must be a Gradient".into()));
        }
        _ => {}
    }
    let r = resource_of(h, gradient, Kind::Gradient)?;
    if r.doc.uid != doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    Ok(Some(r.name))
}

/// The name of the Pattern that the `pattern` of a `PatternColor` assigned to an object of the
/// document `doc` names. The null `pattern` of a color read from a paint whose pattern the document
/// does not have throws, so that assigning it back does not replace the paint.
pub(super) fn assigned_pattern(h: &Host, pattern: &Data, doc: Doc) -> std::result::Result<String, HostError> {
    if matches!(pattern, Data::Null) {
        return Err(HostError::Error("PatternColor.pattern is null; give it a Pattern of the document".into()));
    }
    if handle_of(pattern, Kind::Pattern.class()).is_none() {
        return Err(HostError::Type("PatternColor.pattern must be a Pattern".into()));
    }
    let r = resource_of(h, pattern, Kind::Pattern)?;
    if r.doc.uid != doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    Ok(r.name)
}

/// `Spot.color`: the spot's own color, as a new color object.
fn spot_color(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    Ok(colors::of_paint(&swatch_now(h, &r, kind)?.paint))
}

/// The swatch `this` names, which must not be a built-in one.
fn own_swatch(h: &Host, kind: Kind, a: &[Data]) -> std::result::Result<(Res, Swatch), HostError> {
    let r = this_res(h, a, kind)?;
    let w = swatch_now(h, &r, kind)?;
    if w.is_reserved() { Err(reserved(&r.name)) } else { Ok((r, w)) }
}

/// Puts `paint`, given as `paint.setFill` takes it, in the swatch `r`, whatever kind it was.
fn set_swatch_paint(h: &Host, r: &Res, paint: &Value) -> Answer {
    run_on(h, r.doc, "swatch.edit", &json!({"name": r.name, "paint": paint, "anyKind": true}))?;
    Ok(Data::Undefined)
}

/// `Swatch.color = SpotColor`: makes the swatch a tint swatch of `spot` at `tint` (0 to 100),
/// unless it is that already. A spot swatch keeps its own Spot at 100, and takes no other tint of
/// itself.
fn set_swatch_spot(h: &Host, a: &[Data], spot: &Data, tint: f64) -> Answer {
    let (r, w) = own_swatch(h, Kind::Swatch, a)?;
    let name = assigned_spot(h, spot, r.doc)?;
    let at = colors::unit(tint, 100.0);
    #[allow(clippy::float_cmp)]
    let same = if name == r.name { at == 1.0 } else { w.tint_of() == Some((name.as_str(), at)) };
    if same {
        return Ok(Data::Undefined);
    }
    if name == r.name {
        return Err(HostError::Error(format!("{name} cannot be a tint of itself")));
    }
    set_swatch_paint(h, &r, &json!({"swatch": name, "tint": tint}))
}

/// `Swatch.color = GradientColor`: gives the swatch the gradient of `gradient`, or the default one
/// when the color names none, unless the swatch holds it already.
fn set_swatch_gradient(h: &Host, a: &[Data], gradient: &Data) -> Answer {
    let (r, w) = own_swatch(h, Kind::Swatch, a)?;
    let given = assigned_gradient(h, gradient, r.doc)?;
    if gradients::holds(h, r.doc, given.as_deref(), &w.paint) {
        return Ok(Data::Undefined);
    }
    let paint = given.map_or_else(gradients::default_paint, |name| json!({"swatch": name}));
    set_swatch_paint(h, &r, &paint)
}

/// `Swatch.color = PatternColor`: gives the swatch the pattern `pattern`, unless it holds it already.
/// A swatch keeps no placement of its pattern.
fn set_swatch_pattern(h: &Host, a: &[Data], pattern: &Data) -> Answer {
    let (r, w) = own_swatch(h, Kind::Swatch, a)?;
    let name = assigned_pattern(h, pattern, r.doc)?;
    if matches!(&w.paint, Paint::Pattern { pattern, .. } if *pattern == name) {
        return Ok(Data::Undefined);
    }
    set_swatch_paint(h, &r, &json!({"pattern": name}))
}

/// Gives the swatch `this` names the color of argument 1, with `swatch.edit`.
fn set_swatch_color(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    if kind == Kind::Swatch {
        if let Some((spot, tint)) = colors::spot_parts(arg(a, 1))? {
            return set_swatch_spot(h, a, spot, tint);
        }
        if let Some(gradient) = colors::gradient_part(arg(a, 1)) {
            return set_swatch_gradient(h, a, gradient);
        }
        if let Some((pattern, _)) = patterns::parts(arg(a, 1))? {
            return set_swatch_pattern(h, a, pattern);
        }
    }
    let what = if kind == Kind::Spot { "Spot.color" } else { "Swatch.color" };
    let color = colors::assigned(arg(a, 1), what)?.ok_or_else(|| HostError::Error(format!("{what} cannot be NoColor")))?;
    let (r, w) = own_swatch(h, kind, a)?;
    let Paint::Solid { color: now, swatch: None, .. } = w.paint else {
        // A tint of another swatch, a gradient or a pattern becomes a process color.
        return set_swatch_paint(h, &r, &json!({"color": colors::param(&color)}));
    };
    if w.spot && matches!(color, Color::Gray { .. }) {
        return Err(HostError::Error("a spot's color must be an RGBColor, a CMYKColor or a LabColor".into()));
    }
    // A spot keeps the color space it is given; a process swatch stores an RGB color in a CMYK
    // document as CMYK, as `swatch.edit` does without `keepModel`, unless the color is the
    // swatch's own, which `swatch.edit` keeps as it is.
    let stored = if w.spot { color } else { stored_in(h, r.doc, color) };
    if now == color || now == stored {
        return Ok(Data::Undefined);
    }
    let mut params = json!({"name": r.name, "color": colors::param(&color)});
    if w.spot {
        params["keepModel"] = json!(true);
    }
    run_on(h, r.doc, "swatch.edit", &params)?;
    Ok(Data::Undefined)
}

/// `color` as `swatch.edit` stores it in the document `doc` without `keepModel`: an RGB color in a
/// CMYK document becomes CMYK through the color settings with the profiles `doc` is assigned,
/// whichever document is in front.
pub(super) fn stored_in(h: &Host, doc: Doc, color: Color) -> Color {
    with_doc(h, doc, |_, st| match color {
        Color::Rgb { .. } if st.doc.color_mode != crate::doc::ColorMode::Rgb => {
            let cms = crate::cmd::colormgmt::doc_cms(&st.doc);
            cms.convert(&color, st.doc.color_mode.model(), cms.settings().intent)
        }
        _ => color,
    })
}

/// The `ColorModel` of the Spot `name`: Registration's own, or `SPOT`.
fn spot_model(name: &str) -> &'static str {
    if name == swatch::REGISTRATION { "ColorModel.REGISTRATION" } else { "ColorModel.SPOT" }
}

fn spot_color_type(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    Ok(text(spot_model(&this_res(h, a, kind)?.name)))
}

fn spot_set_color_type(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let model = match arg(a, 1) {
        Data::String(s) if ["ColorModel.SPOT", "ColorModel.PROCESS", "ColorModel.REGISTRATION"].contains(&s.as_str()) => s.as_str(),
        _ => return Err(HostError::Type("colorType must be a ColorModel value".into())),
    };
    let r = this_res(h, a, kind)?;
    if model == spot_model(&r.name) {
        return Ok(Data::Undefined);
    }
    if r.name == swatch::REGISTRATION {
        return Err(reserved(&r.name));
    }
    Err(HostError::Error("a Spot stays a spot color; edit it through its Swatch".into()))
}

fn spot_color_of(h: &Host, kind: Kind, a: &[Data]) -> std::result::Result<Color, HostError> {
    let r = this_res(h, a, kind)?;
    match swatch_now(h, &r, kind)?.paint {
        Paint::Solid { color, .. } => Ok(color),
        _ => Err(HostError::Error(format!("{} is not a solid color", r.name))),
    }
}

fn spot_kind(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    Ok(text(match spot_color_of(h, kind, a)? {
        Color::Rgb { .. } => "SpotColorKind.SPOTRGB",
        Color::Lab { .. } => "SpotColorKind.SPOTLAB",
        Color::Cmyk { .. } | Color::Gray { .. } => "SpotColorKind.SPOTCMYK",
    }))
}

/// `getInternalColor()`: the components of the spot's color, as a new array.
fn spot_internal(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let o = match colors::of_paint(&Paint::solid(spot_color_of(h, kind, a)?)) {
        Data::Object(o) => o,
        _ => Vec::new(),
    };
    Ok(Data::Array(o.into_iter().filter(|(k, _)| k != "typename").map(|(_, v)| v).collect()))
}

// ---- SwatchGroup ----

fn group_members(h: &Host, r: &Res) -> Vec<String> {
    with_doc(h, r.doc, |_, st| {
        st.doc.swatch_groups.iter().find(|g| g.name == r.name).map(|g| g.swatches.iter().map(|w| w.name.clone()).collect()).unwrap_or_default()
    })
}

fn group_all(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    let members = group_members(h, &r);
    h.charge_call(16 * members.len() as u64)?;
    members.iter().map(|n| resource_ref(h, r.doc.uid, Kind::Swatch, n)).collect::<std::result::Result<Vec<_>, _>>().map(Data::Array)
}

/// Moves the swatch or spot argument 1 into the group `this` names, with `swatch.move`.
fn group_add(h: &Host, kind: Kind, a: &[Data], member: Kind) -> Answer {
    let g = this_res(h, a, kind)?;
    let w = resource_of(h, arg(a, 1), member)?;
    if w.doc.uid != g.doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    let (sw, group) =
        with_doc(h, w.doc, |_, st| find_swatch(&st.doc, &w.name).map(|(s, g)| (s.clone(), g.map(str::to_string)))).ok_or_else(|| member.stale())?;
    if sw.is_reserved() {
        return Err(reserved(&w.name));
    }
    if !matches!(sw.paint, Paint::Solid { .. }) {
        return Err(HostError::Error(format!("a color group holds solid colors only, and {} is not one", w.name)));
    }
    if group.as_deref() == Some(g.name.as_str()) {
        return Ok(Data::Undefined);
    }
    run_on(h, g.doc, "swatch.move", &json!({"names": [w.name], "group": g.name}))?;
    Ok(Data::Undefined)
}

fn group_add_swatch(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    group_add(h, kind, a, Kind::Swatch)
}

fn group_add_spot(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    group_add(h, kind, a, Kind::Spot)
}

/// `SwatchGroup.removeAll()`: deletes the group's swatches and keeps the group.
fn group_remove_all(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    let members = group_members(h, &r);
    h.charge_call(16 * members.len() as u64)?;
    if members.is_empty() {
        return Ok(Data::Undefined);
    }
    run_on(h, r.doc, "swatch.delete", &json!({"names": members, "unlink": true}))?;
    let mut t = h.dom.resources.borrow_mut();
    for m in &members {
        t.remove(r.doc.uid, Kind::Swatch, m);
    }
    Ok(Data::Undefined)
}

// ---- Symbol and SymbolItem ----

fn symbol_duplicate(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    create(h, r.doc, Kind::Symbol, "symbol.duplicate", &json!({"name": r.name}))
}

/// The ids of a document's symbol instances, in the order of its page items, and how many page
/// items it looked at.
fn instances(h: &Host, st: &DocState) -> std::result::Result<(Vec<NodeId>, usize), HostError> {
    let items = page_items(h, st)?;
    let ids = items.iter().copied().filter(|i| st.doc.node(*i).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }))).collect();
    Ok((ids, items.len()))
}

/// The `SymbolItems` of a layer or group, whose members are in `layers.rs`.
fn scoped(a: &[Data]) -> Option<super::layers::ScopedArt> {
    super::layers::scoped_art(a, "SymbolItems")
}

/// The document of a document's `SymbolItems` and its symbol instances; the page items scanned for
/// them are charged to the run.
fn instances_of(h: &Host, a: &[Data]) -> std::result::Result<(Doc, Vec<NodeId>), HostError> {
    let doc = doc_of(h, arg(a, 0), "SymbolItems")?;
    let (ids, scanned) = with_doc(h, doc, |_, st| instances(h, st))?;
    h.charge_call(scanned as u64)?;
    Ok((doc, ids))
}

fn sitems_typename(h: &Host, _: Kind, a: &[Data]) -> Answer {
    scoped(a).map_or_else(|| Ok(text("SymbolItems")), |s| s.typename(h, a))
}

fn sitems_length(h: &Host, _: Kind, a: &[Data]) -> Answer {
    if let Some(s) = scoped(a) {
        return s.length(h, a);
    }
    Ok(num(float(instances_of(h, a)?.1.len() as u64)))
}

fn sitems_parent(h: &Host, _: Kind, a: &[Data]) -> Answer {
    if let Some(s) = scoped(a) {
        return s.parent(h, a);
    }
    let doc = doc_of(h, arg(a, 0), "SymbolItems")?;
    Ok(doc_ref(h, doc.uid))
}

fn sitems_at(h: &Host, _: Kind, a: &[Data]) -> Answer {
    if let Some(s) = scoped(a) {
        return s.at(h, a);
    }
    let (doc, ids) = instances_of(h, a)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = whole(*n).and_then(|i| usize::try_from(i).ok()) else { return Ok(Data::Undefined) };
    Ok(with_doc(h, doc, |_, st| ids.get(i).map_or(Data::Undefined, |id| item_ref(h, st, *id))))
}

fn sitems_by_name(h: &Host, _: Kind, a: &[Data]) -> Answer {
    if let Some(s) = scoped(a) {
        return s.by_name(h, a);
    }
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    let (doc, ids) = instances_of(h, a)?;
    with_doc(h, doc, |_, st| {
        let id = ids.iter().find(|i| st.doc.node(**i).and_then(|n| n.name.as_deref()) == Some(name.as_str()));
        id.map(|id| item_ref(h, st, *id)).ok_or_else(|| HostError::Error(NOT_FOUND.into()))
    })
}

fn sitems_index(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    if let Some(s) = scoped(a) {
        return s.index(h, a);
    }
    match arg(a, 1) {
        Data::String(_) => sitems_by_name(h, kind, a),
        Data::Number(_) => match sitems_at(h, kind, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `symbolItems.add(symbol)`: an instance of `symbol` at the center of the first artboard, on top of
/// the layer's or group's contents (the document's: the current layer's).
fn sitems_add(h: &Host, _: Kind, a: &[Data]) -> Answer {
    let (doc, container) = super::layers::art_scope(h, arg(a, 0), "SymbolItems")?;
    let sym = resource_of(h, arg(a, 1), Kind::Symbol)?;
    if sym.doc.uid != doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    if let Some(c) = container {
        super::layers::check_container(h, doc, c)?;
    }
    // The id is read from the command's own result, which holds every id exactly.
    let mut params = json!({"name": sym.name});
    if let (Some(c), Some(o)) = (container, params.as_object_mut()) {
        o.insert("parent".into(), json!(c.0));
    }
    let (_, out) = on_doc(h, doc.uid, true, |h| command_value(h, "symbol.place", &params))?;
    let id = out["id"].as_u64().ok_or_else(|| HostError::Error("the instance was not made".into()))?;
    Ok(with_doc(h, doc, |_, st| item_ref(h, st, NodeId(id))))
}

/// `symbolItems.removeAll()`: deletes every instance in one command. A hidden or locked one, one in
/// a hidden or locked layer or group, or one on a locked artboard stops it before anything is
/// deleted, and so does an image that would be left first in an ordinary group named as a tracing.
/// The symbols stay.
fn sitems_remove_all(h: &Host, _: Kind, a: &[Data]) -> Answer {
    if let Some(s) = scoped(a) {
        return s.remove_all(h, a);
    }
    let (doc, ids) = instances_of(h, a)?;
    let (refused, on_locked) = with_doc(h, doc, |_, st| {
        let refused: Vec<u64> = ids.iter().filter(|i| !editable(&st.doc, **i)).map(|i| i.0).take(20).collect();
        let locks = st.doc.locked_artboards();
        let on_locked: Vec<u64> = ids.iter().filter(|i| locks.holds_id(**i)).map(|i| i.0).take(20).collect();
        (refused, on_locked)
    });
    if !refused.is_empty() {
        let list = refused.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        return Err(HostError::Error(format!("cannot delete hidden or locked symbol instances: {list}")));
    }
    if !on_locked.is_empty() {
        let list = on_locked.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        return Err(HostError::Error(format!("{}: {list}", super::ON_LOCKED_ARTBOARD)));
    }
    super::delete_items(h, doc, &ids)
}

/// `symbolItems[key]`: a position, or a name as `getByName` reads it.
fn sitems_key(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    super::at_key(a, |a| sitems_at(h, kind, a), |a| sitems_by_name(h, kind, a))
}

/// The symbol instance `this` names and its symbol's name, as the Symbols panel lists it.
fn this_instance(h: &Host, a: &[Data]) -> std::result::Result<(Item, String), HostError> {
    let item = item_of(h, arg(a, 0))?;
    let name = with_doc(h, item.doc, |_, st| match st.doc.node(item.id).map(|n| &n.kind) {
        Some(NodeKind::SymbolInstance { symbol, .. }) => Some(st.doc.base_symbol(symbol).to_string()),
        _ => None,
    });
    name.map(|n| (item, n)).ok_or_else(|| HostError::Type("this is not a SymbolItem".into()))
}

fn sitem_symbol(h: &Host, _: Kind, a: &[Data]) -> Answer {
    let (item, name) = this_instance(h, a)?;
    resource_ref(h, item.doc.uid, Kind::Symbol, &name)
}

/// `SymbolItem.symbol = symbol`: `symbol.replace` for this instance.
fn sitem_set_symbol(h: &Host, _: Kind, a: &[Data]) -> Answer {
    let sym = resource_of(h, arg(a, 1), Kind::Symbol)?;
    let (item, now) = this_instance(h, a)?;
    if sym.doc.uid != item.doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    if sym.name == now {
        return Ok(Data::Undefined);
    }
    check_editable(h, item)?;
    run_on(h, item.doc, "symbol.replace", &json!({"name": sym.name, "ids": [item.id.0]}))?;
    Ok(Data::Undefined)
}

// ---- GraphicStyle and Brush ----

/// Refuses an item that is hidden or locked, in a hidden or locked layer or group, or on a locked artboard.
fn check_editable(h: &Host, item: Item) -> std::result::Result<(), HostError> {
    let (free, on_locked) = with_doc(h, item.doc, |_, st| (editable(&st.doc, item.id), super::on_locked_artboard(h, st, item.id)));
    let why = match (free, on_locked) {
        (true, false) => return Ok(()),
        (true, true) => "it is on a locked artboard",
        (false, _) => "it, or a layer or group it is in, is hidden or locked",
    };
    Err(HostError::Error(format!("Cannot edit page item {}: {why}", item.id.0)))
}

/// How many objects the object `id` is, with those inside it.
fn object_count(d: &Document, id: NodeId) -> u64 {
    fn count(n: &crate::doc::Node) -> u64 {
        1 + n.children().map_or(0, |c| c.iter().map(|c| count(c)).sum())
    }
    d.node(id).map_or(0, count)
}

/// The page item argument 1 of `applyTo` or `mergeTo`: one object of the resource's document that
/// can be edited, charged to the run by the objects it holds.
fn target(h: &Host, r: &Res, a: &[Data]) -> std::result::Result<Item, HostError> {
    if matches!(arg(a, 1), Data::Array(_)) {
        return Err(HostError::Type("give one page item".into()));
    }
    let item = same_doc_item(h, r.doc, arg(a, 1))?;
    check_editable(h, item)?;
    let n = with_doc(h, item.doc, |_, st| object_count(&st.doc, item.id));
    h.charge_call(16 * n)?;
    Ok(item)
}

fn style_apply(h: &Host, kind: Kind, a: &[Data], add: bool) -> Answer {
    let r = this_res(h, a, kind)?;
    let item = target(h, &r, a)?;
    run_on(h, r.doc, "graphicStyle.apply", &json!({"name": r.name, "ids": [item.id.0], "add": add}))?;
    Ok(Data::Undefined)
}

fn style_apply_to(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    style_apply(h, kind, a, false)
}

fn style_merge_to(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    style_apply(h, kind, a, true)
}

/// `Brush.applyTo(path)`: `brush.apply` for one path, unless its stroke already draws this brush
/// with no brush options and the brush is the current one. A guide, a clipping path, and a path
/// that shows the paint of the compound path or compound shape it is in, at any depth, draw no
/// brush, so they throw.
fn brush_apply_to(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let r = this_res(h, a, kind)?;
    let item = target(h, &r, a)?;
    let (path, brushable, same) = with_doc(h, item.doc, |_, st| {
        let n = st.doc.node(item.id);
        let path = n.is_some_and(|n| matches!(n.kind, NodeKind::Path { .. }));
        let own_paint = n.is_some_and(|n| crate::cmd::appearance_owner(&st.doc, n).id == item.id);
        let brushable = n.is_some_and(|n| matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. })) && own_paint;
        let stroke = n.and_then(|n| n.appearance.stroke());
        let drawn =
            stroke.is_some_and(|s| s.brush.as_deref() == Some(r.name.as_str()) && s.brush_options.is_empty() && s.width > 0.0 && !s.paint.is_none());
        (path, brushable, drawn && vectorcraft_brush::current(&st.doc).as_deref() == Some(r.name.as_str()))
    });
    if !path {
        return Err(HostError::Type("a brush applies to a PathItem only".into()));
    }
    if !brushable {
        return Err(HostError::Error("a brush does not apply to a guide, a clipping path or a path in a compound path or compound shape".into()));
    }
    if !same {
        run_on(h, r.doc, "brush.apply", &json!({"name": r.name, "ids": [item.id.0]}))?;
    }
    Ok(Data::Undefined)
}

// ---- registration ----

/// The enumerations of resources, as frozen objects whose members are `"Name.MEMBER"` strings.
const ENUMS: &[(&str, &[&str])] = &[
    ("SymbolRegistrationPoint", &REGISTRATION),
    ("ColorModel", &["PROCESS", "REGISTRATION", "SPOT"]),
    ("GradientType", &["LINEAR", "RADIAL"]),
    ("SpotColorKind", &["SPOTCMYK", "SPOTLAB", "SPOTRGB"]),
];

pub(super) fn install_enums(realm: &mut Realm) -> std::result::Result<(), RunError> {
    for (name, members) in ENUMS {
        let items = members.iter().map(|m| (m.to_string(), HostItem::Value(Data::String(format!("{name}.{m}"))))).collect();
        realm.define_host_object(name, items)?;
    }
    Ok(())
}

fn doc_collection(h: &Host, kind: Kind, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    Ok(host_ref(kind.collection(), &[float(h.run), float(doc.uid)]))
}

fn doc_symbol_items(h: &Host, _: Kind, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    Ok(host_ref("SymbolItems", &[float(h.run), float(doc.uid)]))
}

/// The members `Document` gets: one collection for each kind, and `symbolItems`.
pub(super) fn document_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("swatches", kget(l, Kind::Swatch, doc_collection), collection("Swatches")),
        ("spots", kget(l, Kind::Spot, doc_collection), collection("Spots")),
        ("gradients", kget(l, Kind::Gradient, doc_collection), collection("Gradients")),
        ("swatchGroups", kget(l, Kind::Group, doc_collection), collection("SwatchGroups")),
        ("patterns", kget(l, Kind::Pattern, doc_collection), collection("Patterns")),
        ("symbols", kget(l, Kind::Symbol, doc_collection), collection("Symbols")),
        ("graphicStyles", kget(l, Kind::Style, doc_collection), collection("GraphicStyles")),
        ("brushes", kget(l, Kind::Brush, doc_collection), collection("Brushes")),
        ("symbolItems", kget(l, Kind::Symbol, doc_symbol_items), collection("SymbolItems")),
    ])
}

/// What `reflect` tells of a member whose value is the collection class `name`.
fn collection(name: &str) -> MemberInfo {
    MemberInfo { collection: true, ..typed(name) }
}

/// The members `SymbolItem` adds to `PageItem`'s.
pub(super) fn symbol_item_members(l: &Link) -> Vec<Described> {
    named(vec![("symbol", kproperty(l, Kind::Symbol, sitem_symbol, sitem_set_symbol), typed("Symbol"))])
}

/// The collection classes, and one class for each kind of resource.
pub(super) fn classes(l: &Link) -> Vec<HostClass> {
    let mut out = Vec::new();
    for kind in KINDS {
        let one = kind.class();
        let mut m = named(vec![
            ("typename", typename_of(kind.collection()), typed("string")),
            ("length", kget(l, kind, coll_length), typed("number")),
            ("parent", kget(l, kind, coll_parent), typed("Document")),
            ("index", kmethod(l, kind, coll_index), returns(one, &[("itemKey", "*")])),
            ("getByName", kmethod(l, kind, coll_by_name), returns(one, &[("name", "string")])),
        ]);
        if kind != Kind::Brush {
            m.push(("removeAll".into(), kmethod(l, kind, coll_remove_all), returns("undefined", &[])));
        }
        match kind {
            Kind::Swatch => {
                m.push(("add".into(), kmethod(l, kind, swatches_add), returns(one, &[])));
                m.push(("getSelected".into(), kmethod(l, kind, swatches_selected), returns("Array", &[])));
            }
            Kind::Spot => m.push(("add".into(), kmethod(l, kind, spots_add), returns(one, &[]))),
            Kind::Gradient => m.push(("add".into(), kmethod(l, kind, gradients_add), returns(one, &[]))),
            Kind::Group => m.push(("add".into(), kmethod(l, kind, groups_add), returns(one, &[]))),
            Kind::Pattern => m.push(("add".into(), kmethod(l, kind, patterns_add), returns(one, &[]))),
            Kind::Symbol => m.push((
                "add".into(),
                kmethod(l, kind, symbols_add),
                returns(one, &[("sourceArt", "PageItem"), ("registrationPoint", "SymbolRegistrationPoint")]),
            )),
            Kind::Style | Kind::Brush => {}
        }
        out.push(class(kind.collection(), None, m, Some(kfunction(l, kind, coll_key))));

        let mut m = named(vec![("typename", kget(l, kind, res_typename), typed("string")), ("parent", kget(l, kind, res_parent), typed("*"))]);
        if kind == Kind::Brush {
            m.push(("name".into(), kget(l, kind, res_name), typed("string")));
        } else {
            m.push(("name".into(), kproperty(l, kind, res_name, res_set_name), typed("string")));
            m.push(("remove".into(), kmethod(l, kind, res_remove), returns("undefined", &[])));
        }
        let extra = match kind {
            Kind::Swatch => vec![("color", kproperty(l, kind, swatch_color, set_swatch_color), typed("Color"))],
            Kind::Spot => vec![
                ("color", kproperty(l, kind, spot_color, set_swatch_color), typed("Color")),
                ("colorType", kproperty(l, kind, spot_color_type, spot_set_color_type), typed("ColorModel")),
                ("spotKind", kget(l, kind, spot_kind), typed("SpotColorKind")),
                ("getInternalColor", kmethod(l, kind, spot_internal), returns("Array", &[])),
            ],
            Kind::Gradient => gradients::gradient_members(l),
            Kind::Group => vec![
                ("addSwatch", kmethod(l, kind, group_add_swatch), returns("undefined", &[("swatch", "Swatch")])),
                ("addSpot", kmethod(l, kind, group_add_spot), returns("undefined", &[("spot", "Spot")])),
                ("getAllSwatches", kmethod(l, kind, group_all), returns("Array", &[])),
                ("removeAll", kmethod(l, kind, group_remove_all), returns("undefined", &[])),
            ],
            Kind::Pattern => Vec::new(),
            Kind::Symbol => vec![("duplicate", kmethod(l, kind, symbol_duplicate), returns("Symbol", &[]))],
            Kind::Style => vec![
                ("applyTo", kmethod(l, kind, style_apply_to), returns("undefined", &[("artItem", "PageItem")])),
                ("mergeTo", kmethod(l, kind, style_merge_to), returns("undefined", &[("artItem", "PageItem")])),
            ],
            Kind::Brush => vec![("applyTo", kmethod(l, kind, brush_apply_to), returns("undefined", &[("artItem", "PageItem")]))],
        };
        m.extend(named(extra));
        out.push(class(one, None, m, None));
    }
    let k = Kind::Symbol;
    out.push(class(
        "SymbolItems",
        None,
        named(vec![
            ("typename", kget(l, k, sitems_typename), typed("string")),
            ("length", kget(l, k, sitems_length), typed("number")),
            ("parent", kget(l, k, sitems_parent), typed("*")),
            ("index", kmethod(l, k, sitems_index), returns("SymbolItem", &[("itemKey", "*")])),
            ("getByName", kmethod(l, k, sitems_by_name), returns("SymbolItem", &[("name", "string")])),
            ("add", kmethod(l, k, sitems_add), returns("SymbolItem", &[("symbol", "Symbol")])),
            ("removeAll", kmethod(l, k, sitems_remove_all), returns("undefined", &[])),
        ]),
        Some(kfunction(l, k, sitems_key)),
    ));
    out.extend(gradients::stop_classes(l));
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Kind, MAX_SLOTS, Table, names};
    use crate::{DocState, Document};

    #[test]
    fn a_check_visits_only_the_documents_that_changed() {
        let mut docs = vec![DocState::new(Document::new(612.0, 792.0), None), DocState::new(Document::new(612.0, 792.0), None)];
        let (one, two) = (docs[0].uid, docs[1].uid);
        let held = names(&docs[0].doc, Kind::Swatch);
        assert!(held.len() > 1, "a new document has swatches");
        let mut t = Table::default();
        let slots: Vec<usize> = held.iter().map(|n| t.slot(one, Kind::Swatch, n).unwrap_or(usize::MAX)).collect();
        let other = t.slot(two, Kind::Swatch, &held[0]).unwrap_or(usize::MAX);
        assert!(t.forget(&docs) > 0, "the first check compares every held slot");
        assert_eq!(t.forget(&docs), 0, "documents unchanged since the last check are not visited");
        docs[1].doc = Arc::new((*docs[1].doc).clone());
        let names_of_two = names(&docs[1].doc, Kind::Swatch).len() as u64;
        assert_eq!(t.forget(&docs), 1 + names_of_two, "only the changed document's slot and names are compared");
        assert_eq!(t.name(other, two, Kind::Swatch), Some(held[0].as_str()));
        assert_eq!(slots.len(), held.len());
        assert!(slots.iter().zip(&held).all(|(s, n)| t.name(*s, one, Kind::Swatch) == Some(n.as_str())));
        docs.remove(0);
        assert_eq!(t.forget(&docs), held.len() as u64, "a closed document's slots are compared once");
        assert!(slots.iter().all(|s| t.name(*s, one, Kind::Swatch).is_none()), "a closed document's objects go stale");
        assert_eq!(t.forget(&docs), 0);
    }

    #[test]
    fn a_run_holds_a_bounded_number_of_resource_objects() {
        let mut t = Table::default();
        for i in 0..MAX_SLOTS {
            assert!(t.slot(1, Kind::Swatch, &format!("s{i}")).is_ok());
        }
        assert_eq!(t.slot(1, Kind::Swatch, "s0").ok(), Some(0), "a resource already held takes no new slot");
        assert!(t.slot(1, Kind::Swatch, "one more").is_err());
    }

    #[test]
    fn a_rename_onto_a_held_name_leaves_the_old_object_stale() {
        let mut t = Table::default();
        let (a, b) = (t.slot(1, Kind::Swatch, "A").unwrap_or(9), t.slot(1, Kind::Swatch, "B").unwrap_or(9));
        let spot = t.slot(1, Kind::Spot, "A").unwrap_or(9);
        t.rename(1, Kind::Swatch, "A", "B");
        assert_eq!(t.name(a, 1, Kind::Swatch), Some("B"));
        assert_eq!(t.name(spot, 1, Kind::Spot), Some("B"), "the spot object follows the swatch's rename");
        assert_eq!(t.name(b, 1, Kind::Swatch), None);
        assert_eq!(t.name(a, 2, Kind::Swatch), None, "a slot answers for its own document only");
    }
}
