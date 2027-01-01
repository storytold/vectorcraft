//! New art's paints while the document in front lacks a pattern they use.
//!
//! [`PaintDefaults`] belong to no document, so Undo of the step that added a pattern, or a switch to
//! another document, can leave them painted with a pattern the document in front does not have.
//! [`PaintDefaults::settle_patterns`] then gives the fill or stroke the paint it had before, and
//! keeps the pattern for when Redo or a switch back brings it to the front again.
//!
//! The default fill and stroke belong to no document either. While they are untouched, they take the
//! color mode of the document that comes to the front ([`PaintDefaults::follow_color_mode`]).

use vectorcraft_color::Color;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode};

use super::{Document, Paint, PaintDefaults, SwatchPlace};

/// A current paint and the placement it takes from its swatch.
#[derive(Clone, Debug, PartialEq)]
struct PlacedPaint(Paint, Option<SwatchPlace>);

/// The most paints [`Slot::seen`] and patterns [`Slot::absent`] hold.
const MOST_KEPT: usize = 32;

/// The patterns taken out of [`PaintDefaults`] and what they were painted with before, and whether the
/// fill and stroke are still the defaults of the last reset. It travels with the paints, so whatever
/// puts earlier paints back puts this back too, and it does not count when two [`PaintDefaults`] are
/// compared.
#[derive(Clone, Debug, Default)]
pub struct KeptPatterns {
    fill: Slot<PlacedPaint>,
    stroke: Slot<PlacedPaint>,
    template: Slot<Option<Appearance>>,
}

impl PartialEq for KeptPatterns {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl KeptPatterns {
    /// The fill (`fill`) or stroke was chosen anew: no kept pattern replaces it. What is kept for the
    /// template stays, as a chosen fill or stroke never repaints the template's rows.
    fn chosen(&mut self, fill: bool) {
        if fill { self.fill.chosen() } else { self.stroke.chosen() }
    }

    /// The fill, the stroke and the template were chosen anew ([`KeptPatterns::chosen`]).
    pub fn all_chosen(&mut self) {
        self.look_chosen(true, true);
    }

    /// The template and the indicated proxies were chosen anew.
    pub fn look_chosen(&mut self, fill: bool, stroke: bool) {
        if fill {
            self.chosen(true);
        }
        if stroke {
            self.chosen(false);
        }
        self.template.chosen();
    }

    /// The indicated proxies came with a whole look (a graphic style's or an object's): they are no
    /// untouched defaults any more. The patterns kept for them stay.
    pub fn look_taken(&mut self, fill: bool, stroke: bool) {
        for slot in [fill.then_some(&mut self.fill), stroke.then_some(&mut self.stroke)].into_iter().flatten() {
            if slot.untouched.take().is_some() {
                slot.choices = slot.choices.wrapping_add(1);
            }
        }
    }

    /// Take what `from` keeps for each paint taken from its [`PaintDefaults`], or chosen anew
    /// since `left`.
    pub fn take(&mut self, from: &Self, left: &Self, fill: bool, stroke: bool, template: bool) {
        if fill || from.fill.choices != left.fill.choices {
            self.fill.clone_from(&from.fill);
        }
        if stroke || from.stroke.choices != left.stroke.choices {
            self.stroke.clone_from(&from.stroke);
        }
        if template || from.template.choices != left.template.choices {
            self.template.clone_from(&from.template);
        }
    }

    /// Kept fills or strokes, including stand-ins. Convert only if the live paint changed.
    pub fn kept_paints_mut(&mut self, fill: bool) -> impl Iterator<Item = &mut Paint> {
        let slot = if fill { &mut self.fill } else { &mut self.stroke };
        slot.values_mut().map(|p| &mut p.0)
    }

    /// Kept templates, including stand-ins. Convert only if the live template changed.
    pub fn kept_templates_mut(&mut self) -> impl Iterator<Item = &mut Appearance> {
        self.template.values_mut().flatten()
    }

    /// About how many bytes it keeps on the heap.
    pub fn heap_bytes(&self) -> usize {
        let template = |a: &Option<Appearance>| a.as_ref().map_or(0, vectorcraft_doc::appearance_heap_bytes);
        let paint = |p: &PlacedPaint| vectorcraft_doc::paint_heap_bytes(&p.0);
        self.fill.heap_bytes(paint) + self.stroke.heap_bytes(paint) + self.template.heap_bytes(template)
    }
}

/// One of new art's fill, stroke and template.
#[derive(Clone, Debug)]
struct Slot<T> {
    /// For fill and stroke, what the slot held since its last value without a pattern, the current value last.
    /// Empty for the template.
    seen: Vec<T>,
    /// The values taken out because the document in front lacked their patterns, the newest last.
    absent: Vec<Absent<T>>,
    /// The document (its session id) that was in front when the slot last settled.
    front: Option<u64>,
    /// Counts explicit choices, including those that leave the paint unchanged.
    choices: u64,
    /// For fill and stroke, the default paint while nothing but patterns has been chosen since the
    /// last reset. `None` for the template.
    untouched: Option<T>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self { seen: vec![], absent: vec![], front: None, choices: 0, untouched: None }
    }
}

/// A value taken out of a [`Slot`].
#[derive(Clone, Debug)]
struct Absent<T> {
    value: T,
    /// What the slot holds in its place. Once its paints change, `value` is forgotten.
    stand_in: T,
    /// The earlier values the slot held when `value` was taken out, empty for the template.
    seen: Vec<T>,
    /// The document that had the patterns of `value`.
    home: u64,
    /// `value` was taken out when another document came to the front, rather than by an edit of `home`.
    away: bool,
}

/// A value of a [`Slot`], which can use patterns.
trait Patterned: Clone + PartialEq {
    /// Whether the stand-in needs earlier values.
    const KEEPS_SEEN: bool;

    /// Does it satisfy `test` for the name of any pattern it uses?
    fn any_pattern(&self, test: &dyn Fn(&str) -> bool) -> bool;

    /// Restore the kept paints while preserving other edits, or return None if repainted.
    fn restored(&self, now: &Self, stand_in: &Self) -> Option<Self>;

    /// Does it use a pattern that `d` does not have?
    fn lacks(&self, d: &Document) -> bool {
        self.any_pattern(&|name| d.pattern(name).is_none())
    }
}

impl Patterned for Paint {
    const KEEPS_SEEN: bool = true;

    fn any_pattern(&self, test: &dyn Fn(&str) -> bool) -> bool {
        matches!(self, Paint::Pattern { pattern, .. } if test(pattern))
    }

    fn restored(&self, now: &Self, stand_in: &Self) -> Option<Self> {
        (now == stand_in).then(|| self.clone())
    }
}

impl Patterned for PlacedPaint {
    const KEEPS_SEEN: bool = true;

    fn any_pattern(&self, test: &dyn Fn(&str) -> bool) -> bool {
        self.0.any_pattern(test)
    }

    fn restored(&self, now: &Self, stand_in: &Self) -> Option<Self> {
        (now == stand_in).then(|| self.clone())
    }
}

impl Patterned for Option<Appearance> {
    const KEEPS_SEEN: bool = false;

    fn any_pattern(&self, test: &dyn Fn(&str) -> bool) -> bool {
        self.iter().flat_map(|a| &a.items).any(|it| it.paint().any_pattern(test))
    }

    fn restored(&self, now: &Self, stand_in: &Self) -> Option<Self> {
        let (kept, stand_in) = (self.as_ref()?, stand_in.as_ref()?);
        let mut now = now.clone()?;
        let mut rows = stand_in.items.iter().zip(&kept.items).peekable();
        for row in &mut now.items {
            if let Some((before, kept)) = rows.peek()
                && row.is_fill() == before.is_fill()
                && row.paint() == before.paint()
            {
                *row.paint_mut() = kept.paint().clone();
                rows.next();
            } else if !row.paint().is_none() {
                return None;
            }
        }
        rows.next().is_none().then_some(Some(now))
    }
}

impl<T> Slot<T> {
    /// Name each document by what `to` gives for its session id.
    #[cfg(feature = "test-access")]
    fn rename_documents(&mut self, to: impl Fn(u64) -> u64) {
        self.front = self.front.map(&to);
        for kept in &mut self.absent {
            kept.home = to(kept.home);
        }
    }

    fn chosen(&mut self) {
        self.absent.clear();
        self.untouched = None;
        self.choices = self.choices.wrapping_add(1);
    }

    fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        let absent = self.absent.iter_mut().flat_map(|a| [&mut a.value, &mut a.stand_in].into_iter().chain(&mut a.seen));
        self.seen.iter_mut().chain(absent).chain(&mut self.untouched)
    }

    fn heap_bytes(&self, value: impl Fn(&T) -> usize) -> usize {
        let absent = self.absent.iter().flat_map(|a| [&a.value, &a.stand_in].into_iter().chain(&a.seen));
        self.seen.capacity() * size_of::<T>()
            + self.absent.capacity() * size_of::<Absent<T>>()
            + self.absent.iter().map(|a| a.seen.capacity() * size_of::<T>()).sum::<usize>()
            + self.seen.iter().chain(absent).chain(&self.untouched).map(value).sum::<usize>()
    }
}

impl Slot<PlacedPaint> {
    /// Give `now` the paint `shipped` when it is the untouched default in a color of the mode other
    /// than `mode`. The same paint kept behind a pattern changes with it.
    fn follow(&mut self, now: &mut Paint, place: &mut Option<SwatchPlace>, shipped: Paint, mode: ColorMode) {
        let in_mode = |p: &Paint| matches!(p, Paint::Solid { color: Color::Cmyk { .. }, .. }) == (mode == ColorMode::Cmyk);
        let Some(old) = self.untouched.clone().filter(|u| u.0 == *now && u.1 == *place && !in_mode(&u.0)) else { return };
        let shipped = PlacedPaint(shipped, None);
        self.values_mut().filter(|p| **p == old).for_each(|p| p.clone_from(&shipped));
        (*now, *place) = (shipped.0, shipped.1);
    }

    /// Settle the current paint and its swatch placement together for the document in front.
    fn settle_paint(&mut self, now: &mut Paint, place: &mut Option<SwatchPlace>, d: &Document, front: u64, redone: bool) -> bool {
        let mut current = PlacedPaint(std::mem::replace(now, Paint::None), place.take());
        let settled = self.settle(&mut current, d, front, redone, |seen, _| {
            seen.iter().rev().find(|p| !p.lacks(d)).cloned().unwrap_or(PlacedPaint(Paint::None, None))
        });
        (*now, *place) = (current.0, current.1);
        settled
    }
}

impl<T: Patterned> Slot<T> {
    /// Settle `now` for `d`, document `front`: put back a value kept for it, or put `stand_in` (given
    /// the earlier values and `now`) in place of one whose patterns `d` lacks. `redone`: Redo just
    /// brought `d` back. Returns whether another document was in front when it last settled, or a
    /// stand-in took the place of `now`.
    fn settle(&mut self, now: &mut T, d: &Document, front: u64, redone: bool, stand_in: impl FnOnce(&[T], &T) -> T) -> bool {
        let switched = self.front != Some(front);
        let mut home = self.front.unwrap_or(front);
        if switched && let Some(i) = self.absent.iter().rposition(|a| a.home == front && a.away && !a.value.lacks(d)) {
            // Put back the stand-ins taken out since leaving this document.
            while self.absent.len() > i + 1 {
                let Some(kept) = self.absent.pop() else { break };
                let Some(restored) = kept.value.restored(now, &kept.stand_in) else {
                    self.absent.clear();
                    break;
                };
                *now = restored;
                self.seen = kept.seen;
            }
        }
        while let Some(last) = self.absent.last_mut() {
            let at_home = front == last.home;
            let Some(restored) = last.value.restored(now, &last.stand_in) else {
                self.absent.clear();
                break;
            };
            if last.value.lacks(d) {
                if switched && last.away && !at_home {
                    // Choose the stand-in again for the document now in front, keeping the pattern's home.
                    if let Some(kept) = self.absent.pop() {
                        *now = restored;
                        self.seen = kept.seen;
                        home = kept.home;
                    }
                    break;
                }
                // Only Redo brings back what an edit of its own document took away.
                last.away &= !at_home;
                break;
            } else if (at_home && redone) || (switched && last.away) {
                if let Some(kept) = self.absent.pop() {
                    *now = restored;
                    self.seen = kept.seen;
                }
            } else if at_home {
                // Another edit added a pattern of that name, which new art was not painted with.
                self.absent.pop();
            } else {
                break;
            }
        }
        let stood_in = now.lacks(d);
        if stood_in {
            let stand_in = stand_in(&self.seen, now);
            let value = std::mem::replace(now, stand_in.clone());
            if self.absent.len() == MOST_KEPT {
                self.absent.remove(0);
            }
            self.absent.push(Absent { value, stand_in, seen: self.seen.clone(), home, away: front != home });
            if let Some(i) = self.seen.iter().position(|p| p == now) {
                self.seen.truncate(i + 1);
            }
        }
        self.see(now);
        self.front = Some(front);
        switched || stood_in
    }

    /// Note that the fill or stroke slot holds `now`. A value it held before moves to the end.
    fn see(&mut self, now: &T) {
        if !T::KEEPS_SEEN || self.seen.last() == Some(now) {
            return;
        }
        if !now.any_pattern(&|_| true) {
            self.seen.clear();
        } else if let Some(i) = self.seen.iter().position(|p| p == now) {
            self.seen.remove(i);
        } else if self.seen.len() == MOST_KEPT {
            // The first is the paint without a pattern.
            self.seen.remove(1);
        }
        self.seen.push(now.clone());
    }
}

impl PaintDefaults {
    /// Name each document these paints refer to by what `to` gives for its session id, for a copy of
    /// the session whose documents have other ids.
    #[cfg(feature = "test-access")]
    pub fn rename_documents(&mut self, to: impl Fn(u64) -> u64) {
        self.style_doc = self.style_doc.map(&to);
        self.patterns.fill.rename_documents(&to);
        self.patterns.stroke.rename_documents(&to);
        self.patterns.template.rename_documents(&to);
    }

    /// Choose the fill or stroke for new art, including when taking it from a selected object,
    /// even if it already has this paint.
    pub fn choose(&mut self, fill: bool, paint: Paint) {
        self.choose_placed(fill, paint, None);
    }

    /// Choose the fill or stroke for new art from a swatch that lies on art as `place` says.
    pub fn choose_placed(&mut self, fill: bool, paint: Paint, place: Option<SwatchPlace>) {
        self.choose_keeping_default(fill, paint, place, false);
    }

    /// Choose the fill or stroke that the selection shows. No kept pattern replaces it, as with
    /// [`PaintDefaults::choose`], but an untouched default stays one when the selection shows that
    /// same paint.
    pub fn choose_shown(&mut self, fill: bool, paint: Paint) {
        self.choose_keeping_default(fill, paint, None, true);
    }

    /// Choose a paint. The untouched default behind a pattern stays the default, and so does the
    /// same paint when `same` is on.
    fn choose_keeping_default(&mut self, fill: bool, paint: Paint, place: Option<SwatchPlace>, same: bool) {
        let (slot, now) = if fill { (&mut self.patterns.fill, &mut self.fill) } else { (&mut self.patterns.stroke, &mut self.stroke) };
        let untouched = slot.untouched.take().filter(|u| paint.any_pattern(&|_| true) || (same && u.0 == paint && u.1 == place));
        slot.chosen();
        slot.untouched = untouched;
        *now = paint;
        *self.places.slot_mut(fill) = place;
    }

    /// The shipped look in color mode `mode`: white fill, 1 pt black stroke, nothing else. Until
    /// another paint is chosen, its fill and stroke are untouched defaults, which follow the color
    /// mode of the document in front ([`PaintDefaults::follow_color_mode`]).
    pub fn for_mode(mode: ColorMode) -> Self {
        let look = Appearance::default_art_for_mode(mode);
        let (fill, stroke) = (look.fill_paint(), look.stroke_paint());
        let mut patterns = KeptPatterns::default();
        patterns.fill.untouched = Some(PlacedPaint(fill.clone(), None));
        patterns.stroke.untouched = Some(PlacedPaint(stroke.clone(), None));
        Self {
            fill,
            stroke,
            places: Default::default(),
            stroke_width: 1.0,
            appearance: None,
            opacity: 1.0,
            blend: Default::default(),
            style: None,
            style_doc: None,
            inherited: false,
            patterns,
        }
    }

    /// Reset to [`PaintDefaults::for_mode`]. That counts as a choice for the patterns kept: none of
    /// them comes back.
    pub fn reset(&mut self, mode: ColorMode) {
        let shipped = Self::for_mode(mode);
        let mut patterns = std::mem::take(&mut self.patterns);
        patterns.all_chosen();
        patterns.fill.untouched.clone_from(&shipped.patterns.fill.untouched);
        patterns.stroke.untouched.clone_from(&shipped.patterns.stroke.untouched);
        *self = Self { patterns, ..shipped };
    }

    /// Give an untouched default fill or stroke the shipped color of `mode`, when its color is of the
    /// other mode. A paint chosen since the last reset stays as it is.
    pub fn follow_color_mode(&mut self, mode: ColorMode) {
        self.follow_mode_in(mode, true, true);
    }

    /// [`PaintDefaults::follow_color_mode`] for the fill, the stroke or both.
    fn follow_mode_in(&mut self, mode: ColorMode, fill: bool, stroke: bool) {
        if !fill && !stroke {
            return;
        }
        let shipped = Appearance::default_art_for_mode(mode);
        if fill {
            self.patterns.fill.follow(&mut self.fill, &mut self.places.fill, shipped.fill_paint(), mode);
        }
        if stroke {
            self.patterns.stroke.follow(&mut self.stroke, &mut self.places.stroke, shipped.stroke_paint(), mode);
        }
    }

    /// Leave no paint of a pattern that `d`, the document in front (session id `front`), lacks: the
    /// fill and stroke take the last paint before it that `d` can draw (no paint when there was
    /// none), and so do the top fill and stroke of the template, whose other rows of the pattern take
    /// no paint. The pattern comes back with a switch to a document that has it and, `redone`, with
    /// the Redo of the step that added it, unless the paint changed or was chosen again meanwhile
    /// (including a paint taken from a selected object).
    /// The fill and stroke look back over at most 30 patterns, falling back to the paint they had
    /// before any of them.
    ///
    /// An untouched default fill or stroke also takes the color mode of `d` when `d` has just come to
    /// the front, or when that paint has just taken a pattern's place ([`PaintDefaults::follow_color_mode`]).
    pub fn settle_patterns(&mut self, d: &Document, front: u64, redone: bool) {
        let fill = self.patterns.fill.settle_paint(&mut self.fill, &mut self.places.fill, d, front, redone);
        let stroke = self.patterns.stroke.settle_paint(&mut self.stroke, &mut self.places.stroke, d, front, redone);
        self.follow_mode_in(d.color_mode, fill, stroke);
        let (fill, stroke) = (&self.fill, &self.stroke);
        self.patterns.template.settle(&mut self.appearance, d, front, redone, |_, now| {
            let mut a = now.clone()?;
            if let Some(f) = a.fill_mut().filter(|f| f.paint.lacks(d)) {
                f.paint = fill.clone();
            }
            if let Some(s) = a.stroke_mut().filter(|s| s.paint.lacks(d)) {
                s.paint = stroke.clone();
            }
            a.items.iter_mut().map(AppearanceItem::paint_mut).filter(|p| p.lacks(d)).for_each(|p| *p = Paint::None);
            Some(a)
        });
    }
}
