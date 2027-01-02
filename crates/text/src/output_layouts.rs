//! The layouts that making an output shares: the checks for warnings, the measurements and the writer of
//! an export read the same type, and each lays it out. While an [`OutputLayouts`] is held on a thread,
//! [`laid_out`] keeps what it lays out there and gives it to the next caller that asks for an equal text
//! object with the same fonts, hyphenation exceptions and Language packs.
//! Each caller lays out text again when its layout exceeds the budget or has an unknown size.

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::mem::size_of_val;
use std::sync::Arc;

use vectorcraft_doc::TextObject;
use vectorcraft_doc::color::{Color, Paint};

use crate::kept::{KEPT_LAYOUTS_BUDGET, KEPT_LAYOUTS_PER_HASH, LayoutStamp, layout_bytes, paint_bytes, text_bytes, text_hash};
use crate::{FontDb, TextLayout, layout};

/// A layout that [`laid_out`] made, with everything it was made from.
struct Laid {
    stamp: LayoutStamp,
    text: TextObject,
    live_faces: Box<[bool]>,
    layout: Arc<TextLayout>,
}

/// The layouts shared on one thread.
#[derive(Default)]
struct Shared {
    /// The [`OutputLayouts`] held now.
    held: usize,
    /// By [`text_hash`].
    laid: HashMap<u64, Vec<Laid>>,
    bytes: usize,
}

impl Shared {
    fn find(&self, hash: u64, text: &TextObject, stamp: LayoutStamp, live_faces: &[bool]) -> Option<Arc<TextLayout>> {
        self.laid.get(&hash)?.iter().find(|l| l.stamp == stamp && l.text == *text && l.live_faces.as_ref() == live_faces).map(|l| l.layout.clone())
    }

    /// Keep `layout` of `text`, laid out at `stamp`. A layout that does not fit in what is left of
    /// `budget`, one whose memory cannot be counted ([`other_bytes`]) and one past
    /// [`KEPT_LAYOUTS_PER_HASH`] are not kept. The ones kept before stay.
    fn keep(&mut self, hash: u64, text: &TextObject, stamp: LayoutStamp, live_faces: Box<[bool]>, layout: &Arc<TextLayout>, budget: usize) {
        let Some(other) = other_bytes(text, layout) else { return };
        let bytes =
            [layout_bytes(layout), text_bytes(text), size_of_val(live_faces.as_ref()), other].into_iter().fold(self.bytes, usize::saturating_add);
        if bytes > budget {
            return;
        }
        let laid = self.laid.entry(hash).or_default();
        if laid.len() < KEPT_LAYOUTS_PER_HASH {
            laid.push(Laid { stamp, text: text.clone(), live_faces, layout: layout.clone() });
            self.bytes = bytes;
        }
    }
}

/// Count file fonts, gradients, plate sources, source inks, and glyph bitmaps. Return `None` if their size
/// or the size of another layout resource is unknown.
fn other_bytes(text: &TextObject, layout: &TextLayout) -> Option<usize> {
    if text.type_path_paint.is_some() || text.placed_composite_fonts.is_some() {
        return None;
    }
    let fonts = text.file_fonts.as_deref().map_or(0, |f| {
        // Each key is held twice, by the font and by the face bound to it.
        size_of_val(f) + f.fonts.iter().map(|f| 2 * (size_of_val(f) + f.key.len()) + f.family.len() + f.style.len()).sum::<usize>()
    });
    let paints = text.runs.iter().try_fold(0, |sum, r| {
        let style = &r.style;
        let gradients = gradient_bytes(&style.fill)? + gradient_bytes(&style.stroke)?;
        let inks = [style.fill_source_inks.as_deref(), style.stroke_source_inks.as_deref()].into_iter().flatten();
        let ink_bytes = inks
            .map(|inks| {
                let names = inks.iter().filter_map(|(_, name)| name.as_ref()).map(String::capacity).sum::<usize>();
                size_of_val(inks) + inks.capacity() * size_of::<(Color, Option<String>)>() + names
            })
            .sum::<usize>();
        let sources = [style.fill_plate_source.as_deref(), style.stroke_plate_source.as_deref()];
        sources.into_iter().flatten().try_fold(sum + gradients + ink_bytes, |sum, p| Some(sum + size_of_val(p) + paint_bytes(p) + gradient_bytes(p)?))
    })?;
    let glyphs = layout.glyphs.iter().chain(&layout.ruby);
    let images = glyphs.into_iter().try_fold(0, |sum: usize, g| {
        let image = g.image.as_deref().map_or(0, |i| size_of_val(i) + i.blob.bytes.len());
        g.colour.is_none().then_some(sum + image)
    })?;
    Some(fonts + paints + images)
}

/// The bytes that `paint` holds as a gradient, 0 for another paint. `None` for a freeform or contour
/// gradient.
fn gradient_bytes(paint: &Paint) -> Option<usize> {
    let Paint::Gradient(g) = paint else { return Some(0) };
    let names = g.gradient.stops.iter().map(|s| &s.swatch).chain([&g.swatch]).flatten().map(String::len).sum::<usize>();
    (g.freeform.is_none() && g.contour.is_none()).then(|| size_of_val(&**g) + size_of_val(g.gradient.stops.as_slice()) + names)
}

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    static SHARED: RefCell<Shared> = RefCell::default();
}

/// Held while an output is made: until the last one on this thread is dropped, [`laid_out`] shares the
/// layouts it makes on this thread, [`KEPT_LAYOUTS_BUDGET`] bytes of them at most.
pub struct OutputLayouts(PhantomData<*const ()>);

impl OutputLayouts {
    /// Hold this guard on the thread making the output. Nested guards share layouts until the last guard is dropped.
    #[must_use]
    pub fn begin() -> Self {
        SHARED.with_borrow_mut(|shared| shared.held += 1);
        Self(PhantomData)
    }
}

impl Drop for OutputLayouts {
    fn drop(&mut self) {
        let ended = SHARED.with_borrow_mut(|shared| {
            shared.held = shared.held.saturating_sub(1);
            (shared.held == 0).then(|| std::mem::take(shared))
        });
        drop(ended);
    }
}

/// [`layout`] of `t` with the global font database, shared with the other callers on this thread while an
/// [`OutputLayouts`] is held.
pub fn laid_out(t: &TextObject) -> Arc<TextLayout> {
    laid_out_within(t, KEPT_LAYOUTS_BUDGET)
}

/// [`laid_out`] that keeps at most `budget` bytes of layouts.
pub(crate) fn laid_out_within(t: &TextObject, budget: usize) -> Arc<TextLayout> {
    let lay = || Arc::new(layout(FontDb::global(), t));
    if SHARED.with_borrow(|shared| shared.held == 0) {
        return lay();
    }
    let (hash, stamp) = (text_hash(t), LayoutStamp::now());
    let live_faces =
        t.file_fonts.as_deref().map_or_else(Box::<[bool]>::default, |f| f.fonts.iter().map(|font| f.face(&font.key).is_some()).collect());
    if let Some(found) = SHARED.with_borrow(|shared| shared.find(hash, t, stamp, &live_faces)) {
        return found;
    }
    let laid = lay();
    keep_if_current((stamp, LayoutStamp::now()), hash, t, live_faces, &laid, budget);
    laid
}

/// Keep a layout only if its inputs stayed the same during layout.
pub(crate) fn keep_if_current(
    (stamp, now): (LayoutStamp, LayoutStamp),
    hash: u64,
    t: &TextObject,
    live_faces: Box<[bool]>,
    laid: &Arc<TextLayout>,
    budget: usize,
) {
    if stamp == now {
        SHARED.with_borrow_mut(|shared| shared.keep(hash, t, stamp, live_faces, laid, budget));
    }
}
