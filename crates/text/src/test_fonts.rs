//! Fonts built in code for tests, so no font file is committed: a small variable font (#296).
//! Compiled for this crate's tests and, with the `test-fonts` feature, for other crates' tests.

use std::sync::atomic::{AtomicBool, Ordering};

use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::glyf::Glyph;
use skrifa::{GlyphId, MetadataProvider};
use write_fonts::FontBuilder;
use write_fonts::tables::fvar::{AxisInstanceArrays, Fvar, InstanceRecord, VariationAxisRecord};
use write_fonts::tables::gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar, Tent};
use write_fonts::types::{F2Dot14, Fixed, NameId, Tag};

/// Whether faces use and keep shaping plans ([`keep_shape_plans`]).
static KEEP_SHAPE_PLANS: AtomicBool = AtomicBool::new(true);

/// Sets whether font faces use and keep shaping plans, for the whole process. When `keep` is false,
/// every shaped segment makes a plan of its own, so a test can compare what kept plans produce with
/// what its own plan produces. Plans a face already holds stay and are used again when it is true.
pub fn keep_shape_plans(keep: bool) {
    KEEP_SHAPE_PLANS.store(keep, Ordering::SeqCst);
}

pub(crate) fn keeps_shape_plans() -> bool {
    KEEP_SHAPE_PLANS.load(Ordering::SeqCst)
}

std::thread_local! {
    /// How many layouts this thread has started ([`layouts_on_this_thread`]).
    static LAYOUTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static INK_OUTLINES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static DECORATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many items this thread has read through [`ByRun`](crate::ByRun) ([`run_items_on_this_thread`]).
    static RUN_ITEMS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn count_run_item() {
    RUN_ITEMS.with(|n| n.set(n.get() + 1));
}

/// How many glyphs and bars this thread has read by run: each one when a
/// [`ByRun`](crate::ByRun) is made, and each one it gives.
pub fn run_items_on_this_thread() -> u64 {
    RUN_ITEMS.with(std::cell::Cell::get)
}

pub(crate) fn count_ink_outline() {
    INK_OUTLINES.with(|n| n.set(n.get() + 1));
}

pub(crate) fn count_decorations() {
    DECORATIONS.with(|n| n.set(n.get() + 1));
}

pub fn ink_work_on_this_thread() -> (u64, u64) {
    (INK_OUTLINES.with(std::cell::Cell::get), DECORATIONS.with(std::cell::Cell::get))
}

pub(crate) fn count_layout() {
    LAYOUTS.with(|n| n.set(n.get() + 1));
}

/// How many layouts this thread has started.
pub fn layouts_on_this_thread() -> u64 {
    LAYOUTS.with(std::cell::Cell::get)
}

/// Drop every layout kept for a first frame, so that a test can draw what laying out again draws.
pub fn drop_kept_layouts() {
    crate::kept::drop_kept_layouts();
}

/// Who holds [`SteadyFonts`] and who changes fonts ([`font_change`]), guarded by [`steadiness`] and
/// signaled through [`STEADINESS_CHANGED`].
struct Steadiness {
    /// Threads that hold a [`SteadyFonts`].
    holders: usize,
    /// Font changes waiting to start.
    waiting: usize,
    /// Of `waiting`, those made on a thread that holds a [`SteadyFonts`].
    holders_waiting: usize,
    /// Whether a font change is under way.
    changing: bool,
}

static STEADINESS: std::sync::Mutex<Steadiness> = std::sync::Mutex::new(Steadiness { holders: 0, waiting: 0, holders_waiting: 0, changing: false });
static STEADINESS_CHANGED: std::sync::Condvar = std::sync::Condvar::new();

fn steadiness() -> std::sync::MutexGuard<'static, Steadiness> {
    STEADINESS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Wait for [`STEADINESS_CHANGED`].
fn await_steadiness(s: std::sync::MutexGuard<'static, Steadiness>) -> std::sync::MutexGuard<'static, Steadiness> {
    STEADINESS_CHANGED.wait(s).unwrap_or_else(std::sync::PoisonError::into_inner)
}

std::thread_local! {
    /// How many [`SteadyFonts`] this thread holds.
    static STEADY: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whether this thread holds the [`FontChange`] under way.
    static CHANGING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While held, a cataloged font database's fonts and its
/// [`FontDb::generation`](crate::FontDb::generation) change only on this thread: a change on another
/// thread (a system font loaded for a character no loaded font covers, fonts added, a rescan, a
/// composite font set or removed) waits until it is dropped, before it publishes anything. So does a
/// change of the hyphenation exceptions ([`crate::set_hyphenation_exceptions`]) or the Language packs
/// ([`crate::hyphen::change_language_packs`]), the other inputs of [`crate::layout_inputs`]. A change
/// on this thread waits until no other thread holds one, unless every other thread that holds one is
/// itself waiting to change fonts. Tests hold it to count the layouts that a cache keyed on the
/// generation keeps. The guards one thread holds count as one, until the last of them is dropped, in
/// whatever order they are.
pub struct SteadyFonts {
    /// Dropped on the thread that made it.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Drop for SteadyFonts {
    fn drop(&mut self) {
        let last = STEADY.with(|n| {
            n.set(n.get() - 1);
            n.get() == 0
        });
        if last {
            steadiness().holders -= 1;
            STEADINESS_CHANGED.notify_all();
        }
    }
}

/// [`SteadyFonts`] for `db`. Catalogs `db`'s installed fonts first: a first scan does not wait for
/// any guard, so this thread can wait for one running on another thread while it holds a guard. A
/// thread's first guard waits for a font change under way, and for a waiting change that can start
/// now. It does not wait for a change that is waiting for guards other threads hold: the thread
/// waiting for this guard may hold one of them.
pub fn steady_fonts(db: &crate::FontDb) -> SteadyFonts {
    db.ensure_catalog();
    if STEADY.with(std::cell::Cell::get) == 0 {
        let mut s = steadiness();
        let waits = |s: &Steadiness| !CHANGING.with(std::cell::Cell::get) && (s.changing || (s.waiting > 0 && s.holders == s.holders_waiting));
        #[cfg(test)]
        gate_decisions().push((std::thread::current().id(), GateAsk::Guard, waits(&s)));
        while waits(&s) {
            s = await_steadiness(s);
        }
        s.holders += 1;
    }
    STEADY.with(|n| n.set(n.get() + 1));
    SteadyFonts { _thread: std::marker::PhantomData }
}

/// Held while a font database's fonts change, from before the change is published until its
/// generation has changed ([`font_change`]).
pub(crate) struct FontChange {
    /// Made while this thread already held one (a change made inside another, as a test hook run
    /// when faces are published can).
    nested: bool,
}

impl Drop for FontChange {
    fn drop(&mut self) {
        if !self.nested {
            CHANGING.with(|c| c.set(false));
            steadiness().changing = false;
            STEADINESS_CHANGED.notify_all();
        }
    }
}

/// [`FontChange`]: waits until no other change is under way and no other thread holds a
/// [`SteadyFonts`] (on a thread that holds one: none that is not itself waiting to change fonts).
/// Inside a change this thread is making, it does not wait.
pub(crate) fn font_change() -> FontChange {
    if CHANGING.with(std::cell::Cell::get) {
        return FontChange { nested: true };
    }
    let holder = STEADY.with(std::cell::Cell::get) > 0;
    let mut s = steadiness();
    #[cfg(test)]
    font_changers().push(std::thread::current().id());
    s.waiting += 1;
    s.holders_waiting += usize::from(holder);
    let waits = |s: &Steadiness| s.changing || if holder { s.holders > s.holders_waiting } else { s.holders > 0 };
    #[cfg(test)]
    gate_decisions().push((std::thread::current().id(), GateAsk::Change, waits(&s)));
    while waits(&s) {
        s = await_steadiness(s);
    }
    s.waiting -= 1;
    s.holders_waiting -= usize::from(holder);
    s.changing = true;
    CHANGING.with(|c| c.set(true));
    FontChange { nested: false }
}

/// Whether a font change on another thread would wait now (a [`SteadyFonts`] is held, or another
/// change is under way).
#[cfg(test)]
pub(crate) fn font_changes_held_back() -> bool {
    let s = steadiness();
    s.holders > 0 || s.changing
}

/// The threads that have asked to change a font database's generation ([`font_change`]).
#[cfg(test)]
pub(crate) fn font_changers() -> std::sync::MutexGuard<'static, Vec<std::thread::ThreadId>> {
    static CHANGERS: std::sync::Mutex<Vec<std::thread::ThreadId>> = std::sync::Mutex::new(Vec::new());
    CHANGERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What a thread asked the gate for: its first [`SteadyFonts`] or a [`FontChange`].
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GateAsk {
    Guard,
    Change,
}

/// Each ask made of the gate, with whether it waited when it was made, recorded under the gate's
/// lock ([`steady_fonts`], [`font_change`]).
#[cfg(test)]
pub(crate) fn gate_decisions() -> std::sync::MutexGuard<'static, Vec<(std::thread::ThreadId, GateAsk, bool)>> {
    static DECISIONS: std::sync::Mutex<Vec<(std::thread::ThreadId, GateAsk, bool)>> = std::sync::Mutex::new(Vec::new());
    DECISIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A first scan of the installed fonts that waits until this is dropped ([`hold_global_scan`]).
pub struct HeldScan {
    _release: std::sync::mpsc::Sender<()>,
}

/// A database whose scan reads `font_dirs` and nothing else, and doesn't end before the
/// [`HeldScan`] is dropped, which a test that panics does too. A test whose own thread waits for the
/// scan while it holds it hangs, until nextest's time limit for a test.
pub fn held_scan(font_dirs: Vec<std::path::PathBuf>) -> (crate::FontDb, HeldScan) {
    held_scan_telling(font_dirs, || {})
}

/// [`held_scan`], which calls `started` on the scan's thread each time a scan starts, before it waits.
pub(crate) fn held_scan_telling(font_dirs: Vec<std::path::PathBuf>, started: impl Fn() + Send + Sync + 'static) -> (crate::FontDb, HeldScan) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let hold: craft::font_catalog::Lister = std::sync::Arc::new(move || {
        started();
        // An error once the `HeldScan` is dropped, which sends nothing.
        let _ = held.lock().unwrap_or_else(std::sync::PoisonError::into_inner).recv();
        Vec::new()
    });
    (crate::FontDb::with_font_dirs_and_lister(font_dirs, hold), HeldScan { _release: release })
}

/// Make [`FontDb::global`](crate::FontDb::global) a database whose installed fonts are those in
/// `font_dirs`, with their first scan held until the [`HeldScan`] is dropped. `None` when the
/// process has made the global database already: a test that needs it is the only one of its binary.
pub fn hold_global_scan(font_dirs: Vec<std::path::PathBuf>) -> Option<HeldScan> {
    let (db, held) = held_scan(font_dirs);
    crate::FontDb::make_global(db).then_some(held)
}

/// The family of [`variable_font`].
pub const VARIABLE_FAMILY: &str = "Varitest Sans";

/// The characters [`variable_font`] widens towards its heaviest weight (simple glyphs in Source Sans
/// 3; the composite ones, like `H`, would need their components varied).
pub const VARIABLE_CHARS: &str = "lIn";

/// How much wider [`VARIABLE_CHARS`] are at the heaviest weight (outlines and advances).
pub const VARIABLE_WIDEN: f32 = 0.25;

/// The bundled Source Sans 3 Regular as a variable font of family [`VARIABLE_FAMILY`]: one weight
/// axis (400–700, default 400, the face itself being Regular) whose maximum makes the glyphs of
/// [`VARIABLE_CHARS`] [`VARIABLE_WIDEN`] wider (outlines and advances, through `gvar`), with the
/// named instances Normal (the default, the face Regular), SemiBold (550) and Bold (700), plus an instance without
/// a name and one named like another (`BOLD`), which style lists leave out. Its version (name ID 5) is
/// `Version 1.000`. `None` when it can't
/// be built.
pub fn variable_font() -> Option<Vec<u8>> {
    variable_font_with(VARIABLE_FAMILY, *b"wght")
}

/// The family of [`space_axis_tag_font`].
pub const SPACE_AXIS_TAG_FAMILY: &str = "Spacetag Sans";

/// [`variable_font`] as family [`SPACE_AXIS_TAG_FAMILY`], its one axis tagged ` wgh`: a tag that starts with a
/// space, which the OpenType tag rules do not allow but a font file can hold. `None` when it can't be built.
pub fn space_axis_tag_font() -> Option<Vec<u8>> {
    variable_font_with(SPACE_AXIS_TAG_FAMILY, *b" wgh")
}

/// [`variable_font`]'s face as family `family`, with `axis_tag` as its axis's tag.
fn variable_font_with(family: &str, axis_tag: [u8; 4]) -> Option<Vec<u8>> {
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    variable_font_built(family, &postscript, "Version 1.000", axis_tag)
}

/// [`variable_font`] as family `family`, its default instance's PostScript name `postscript` and
/// its version `version`.
pub(crate) fn variable_font_named(family: &str, postscript: &str, version: &str) -> Option<Vec<u8>> {
    variable_font_built(family, postscript, version, *b"wght")
}

/// [`variable_font`]'s face as family `family`, PostScript name `postscript`, version `version`
/// and `axis_tag` as its axis's tag.
fn variable_font_built(family: &str, postscript: &str, version: &str, axis_tag: [u8; 4]) -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let (glyf, loca) = (font.glyf().ok()?, font.loca(None).ok()?);
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let charmap = font.charmap();
    let widened: Vec<GlyphId> = VARIABLE_CHARS.chars().filter_map(|c| charmap.map(c)).collect();
    let mut variations = Vec::new();
    for g in 0..u32::from(font.maxp().ok()?.num_glyphs()) {
        let gid = write_fonts::types::GlyphId::new(g);
        let id = GlyphId::new(g);
        let deltas = if widened.contains(&id) {
            let Ok(Some(Glyph::Simple(s))) = loca.get_glyf(id, &glyf) else { return None };
            let wider = |x: f32| (x * VARIABLE_WIDEN).round() as i16;
            let mut d: Vec<GlyphDelta> = s.points().map(|p| GlyphDelta::required(wider(f32::from(p.x)), 0)).collect();
            // The phantom points: left side bearing, advance, top, bottom.
            let advance = wider(metrics.advance_width(id)?);
            d.extend([(0, 0), (advance, 0), (0, 0), (0, 0)].map(|(x, y)| GlyphDelta::required(x, y)));
            vec![GlyphDeltas::new(vec![Tent::new(F2Dot14::from_f32(1.0), None)], d)]
        } else {
            vec![]
        };
        variations.push(GlyphVariations::new(gid, deltas));
    }
    let gvar = Gvar::new(variations, 1).ok()?;
    let axis = VariationAxisRecord {
        axis_tag: Tag::new(&axis_tag),
        min_value: Fixed::from_i32(400),
        default_value: Fixed::from_i32(400),
        max_value: Fixed::from_i32(700),
        flags: 0,
        axis_name_id: NameId::new(256),
    };
    let instance = |name: u16, wght: i32| InstanceRecord {
        subfamily_name_id: NameId::new(name),
        flags: 0,
        coordinates: vec![Fixed::from_i32(wght)],
        post_script_name_id: None,
    };
    let instances = vec![instance(257, 400), instance(258, 550), instance(259, 700), instance(260, 600), instance(261, 650)];
    let fvar = Fvar::new(AxisInstanceArrays::new(vec![axis], instances));
    let full = format!("{family} Regular");
    let name = name_table(&[
        (1, family),
        (2, "Regular"),
        (4, &full),
        (5, version),
        (6, postscript),
        (256, "Weight"),
        (257, "Normal"),
        (258, "SemiBold"),
        (259, "Bold"),
        (261, "BOLD"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(&fvar).ok()?.add_table(&gvar).ok()?;
    // The rest of Source Sans 3's tables as they are.
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`shadowed_fonts`].
pub const SHADOWED_FAMILY: &str = "Shadowtest Sans";

/// Two fonts of family [`SHADOWED_FAMILY`] whose Regular faces share the PostScript name
/// `ShadowtestSans-Regular`: [`variable_font`] as that family (`Version 2.000`), and a static
/// Source Sans 3 Regular of that family and style (`Version 1.500`), as when a static font and the
/// variable font of the same family are both installed. `None` when they can't be built.
pub fn shadowed_fonts() -> Option<(Vec<u8>, Vec<u8>)> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let postscript = "ShadowtestSans-Regular";
    let variable = variable_font_named(SHADOWED_FAMILY, postscript, "Version 2.000")?;
    let font = skrifa::FontRef::new(BASE).ok()?;
    let name = name_table(&[(1, SHADOWED_FAMILY), (2, "Regular"), (4, "Shadowtest Sans Regular"), (5, "Version 1.500"), (6, postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some((variable, builder.build()))
}

/// The family of [`unlisted_variable_font`].
pub const UNLISTED_VARIABLE_FAMILY: &str = "Unlisted Varitest Sans";

/// A variable face with no GSUB: `a.a` is an unencoded alternate named for `a`, but the Glyphs
/// panel has no listed alternates. The weight axis comes from [`variable_font`].
pub fn unlisted_variable_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    let bytes = variable_font()?;
    let font = skrifa::FontRef::new(&bytes).ok()?;
    let mappings = [' ', 'a', 'l']
        .into_iter()
        .map(|c| Some((c, write_fonts::types::GlyphId::new(font.charmap().map(c)?.to_u32()))))
        .collect::<Option<Vec<_>>>()?;
    let cmap = Cmap::from_mappings(mappings).ok()?;
    let name = name_table(&[
        (1, UNLISTED_VARIABLE_FAMILY),
        (2, "Regular"),
        (4, "Unlisted Varitest Sans Regular"),
        (5, "Version 1.000"),
        (6, "UnlistedVaritestSans-Regular"),
        (256, "Weight"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(&cmap).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GSUB") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`two_axis_font`].
pub const TWO_AXIS_FAMILY: &str = "Biaxtest Sans";

/// How much narrower [`two_axis_font`] makes [`VARIABLE_CHARS`] at its narrowest width.
pub const TWO_AXIS_NARROW: f32 = 0.2;

/// The bundled Source Sans 3 Regular as a variable font of family [`TWO_AXIS_FAMILY`] with two axes:
/// weight (`wght` 400–700, default 400), whose maximum makes the glyphs of [`VARIABLE_CHARS`]
/// [`VARIABLE_WIDEN`] wider, and width (`wdth` 75–100, default 100), whose minimum makes them
/// [`TWO_AXIS_NARROW`] narrower (outlines and advances, through `gvar`). Its named instances are
/// Regular (the default), Bold (`wght` 700) and Condensed (`wdth` 75). `None` when it can't be
/// built.
pub fn two_axis_font() -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let (glyf, loca) = (font.glyf().ok()?, font.loca(None).ok()?);
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let charmap = font.charmap();
    let varied: Vec<GlyphId> = VARIABLE_CHARS.chars().filter_map(|c| charmap.map(c)).collect();
    let mut variations = Vec::new();
    for g in 0..u32::from(font.maxp().ok()?.num_glyphs()) {
        let id = GlyphId::new(g);
        let mut deltas = vec![];
        if varied.contains(&id) {
            let Ok(Some(Glyph::Simple(s))) = loca.get_glyf(id, &glyf) else { return None };
            let advance = metrics.advance_width(id)?;
            // At each axis's far end: every point and the advance phantom point moved by `k` of their x.
            let moved = |k: f32| {
                let by = |x: f32| (x * k).round() as i16;
                let mut d: Vec<GlyphDelta> = s.points().map(|p| GlyphDelta::required(by(f32::from(p.x)), 0)).collect();
                d.extend([(0, 0), (by(advance), 0), (0, 0), (0, 0)].map(|(x, y)| GlyphDelta::required(x, y)));
                d
            };
            let peak = |w: f32, d: f32| vec![Tent::new(F2Dot14::from_f32(w), None), Tent::new(F2Dot14::from_f32(d), None)];
            deltas.push(GlyphDeltas::new(peak(1.0, 0.0), moved(VARIABLE_WIDEN)));
            deltas.push(GlyphDeltas::new(peak(0.0, -1.0), moved(-TWO_AXIS_NARROW)));
        }
        variations.push(GlyphVariations::new(write_fonts::types::GlyphId::new(g), deltas));
    }
    let gvar = Gvar::new(variations, 2).ok()?;
    let axis = |tag: &[u8; 4], min: i32, default: i32, max: i32, name: u16| VariationAxisRecord {
        axis_tag: Tag::new(tag),
        min_value: Fixed::from_i32(min),
        default_value: Fixed::from_i32(default),
        max_value: Fixed::from_i32(max),
        flags: 0,
        axis_name_id: NameId::new(name),
    };
    let instance = |name: u16, wght: i32, wdth: i32| InstanceRecord {
        subfamily_name_id: NameId::new(name),
        flags: 0,
        coordinates: vec![Fixed::from_i32(wght), Fixed::from_i32(wdth)],
        post_script_name_id: None,
    };
    let axes = vec![axis(b"wght", 400, 400, 700, 256), axis(b"wdth", 75, 100, 100, 257)];
    let fvar = Fvar::new(AxisInstanceArrays::new(axes, vec![instance(258, 400, 100), instance(259, 700, 100), instance(260, 400, 75)]));
    let name = name_table(&[
        (1, TWO_AXIS_FAMILY),
        (2, "Regular"),
        (4, "Biaxtest Sans Regular"),
        (6, "BiaxtestSans-Regular"),
        (256, "Weight"),
        (257, "Width"),
        (258, "Regular"),
        (259, "Bold"),
        (260, "Condensed"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(&fvar).ok()?.add_table(&gvar).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`optical_size_font`].
pub const OPTICAL_SIZE_FAMILY: &str = "Opsztest Sans";

/// The bundled Source Sans 3 Regular as a variable font of family [`OPTICAL_SIZE_FAMILY`] with
/// weight (`wght` 400–700, default 400) and optical size (`opsz` 6–144, default 12), and named
/// instances `Regular` (`wght` 400, `opsz` 12) and `10pt Bold` (`wght` 700, `opsz` 10). `None`
/// when it can't be built.
pub fn optical_size_font() -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let variations =
        (0..u32::from(font.maxp().ok()?.num_glyphs())).map(|g| GlyphVariations::new(write_fonts::types::GlyphId::new(g), vec![])).collect();
    let gvar = Gvar::new(variations, 2).ok()?;
    let axis = |tag: &[u8; 4], min: i32, default: i32, max: i32, name: u16| VariationAxisRecord {
        axis_tag: Tag::new(tag),
        min_value: Fixed::from_i32(min),
        default_value: Fixed::from_i32(default),
        max_value: Fixed::from_i32(max),
        flags: 0,
        axis_name_id: NameId::new(name),
    };
    let instance = |name: u16, wght: i32, opsz: i32| InstanceRecord {
        subfamily_name_id: NameId::new(name),
        flags: 0,
        coordinates: vec![Fixed::from_i32(wght), Fixed::from_i32(opsz)],
        post_script_name_id: None,
    };
    let axes = vec![axis(b"wght", 400, 400, 700, 256), axis(b"opsz", 6, 12, 144, 257)];
    let fvar = Fvar::new(AxisInstanceArrays::new(axes, vec![instance(258, 400, 12), instance(259, 700, 10)]));
    let name = name_table(&[
        (1, OPTICAL_SIZE_FAMILY),
        (2, "Regular"),
        (4, "Opsztest Sans Regular"),
        (6, "OpsztestSans-Regular"),
        (256, "Weight"),
        (257, "Optical size"),
        (258, "Regular"),
        (259, "10pt Bold"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(&fvar).ok()?.add_table(&gvar).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// A `name` table of Windows English (US) records (name id, string).
pub fn name_table(records: &[(u16, &str)]) -> Option<Vec<u8>> {
    crate::file_font::name_table(records)
}

/// The family of [`vertical_font`].
pub const VERTICAL_FAMILY: &str = "Vertitest Sans";

/// The character whose vertical metrics [`vertical_font`] sets apart: 1.4 em down the column, its
/// vertical origin 1.1 em above the baseline.
pub const VERTICAL_TALL: char = '§';

/// The bundled Source Sans 3 Regular as family [`VERTICAL_FAMILY`] with vertical metrics (`vhea`,
/// `vmtx`, and `VORG` when `vorg`): every glyph one em down the column with its vertical origin at
/// the usual 0.88 em, except [`VERTICAL_TALL`] (1.4 em, origin 1.1 em). Without `VORG` the origin
/// comes from each glyph's top and top side bearing, as in TrueType fonts. `None` when it can't be
/// built.
pub fn vertical_font(vorg: bool) -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let n = font.maxp().ok()?.num_glyphs();
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let tall = font.charmap().map(VERTICAL_TALL)?;
    let cell = |g: GlyphId| -> (u16, i16) { if g == tall { (1400, 1100) } else { (1000, 880) } };
    let be16 = |v: &mut Vec<u8>, x: i16| v.extend_from_slice(&x.to_be_bytes());
    // vmtx: (advance height, top side bearing = origin − the glyph's top) for every glyph.
    let mut vmtx = Vec::with_capacity(4 * usize::from(n));
    for g in 0..u32::from(n) {
        let id = GlyphId::new(g);
        let (advance, origin) = cell(id);
        let top = metrics.bounds(id).map_or(0.0, |b| b.y_max).round() as i16;
        vmtx.extend_from_slice(&advance.to_be_bytes());
        be16(&mut vmtx, origin - top);
    }
    // vhea 1.1: ascent/descent of the em box across the column, then the metrics' count.
    let mut vhea = Vec::with_capacity(36);
    vhea.extend_from_slice(&0x0001_1000_u32.to_be_bytes());
    for x in [500, -500, 0] {
        be16(&mut vhea, x);
    }
    vhea.extend_from_slice(&1400_u16.to_be_bytes());
    for x in [0, 0, 1400, 1, 0, 0, 0, 0, 0, 0, 0] {
        be16(&mut vhea, x);
    }
    vhea.extend_from_slice(&n.to_be_bytes());
    let name = name_table(&[(1, VERTICAL_FAMILY), (2, "Regular"), (4, "Vertitest Sans Regular"), (6, "VertitestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_raw(Tag::new(b"vhea"), vhea);
    builder.add_raw(Tag::new(b"vmtx"), vmtx);
    if vorg {
        // VORG 1.0: the default origin, then the one glyph that differs.
        let mut t = Vec::new();
        for x in [1, 0, 880, 1] {
            be16(&mut t, x);
        }
        t.extend_from_slice(&u16::try_from(tall.to_u32()).ok()?.to_be_bytes());
        be16(&mut t, 1100);
        builder.add_raw(Tag::new(b"VORG"), t);
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`height_font`] with its heights.
pub const HEIGHT_FAMILY: &str = "Heighttest Sans";

/// The family of [`height_font`] without them.
pub const HEIGHTLESS_FAMILY: &str = "Heightlesstest Sans";

/// The cap height and x height [`height_font`] gives, in font units (1,000 to the em).
pub const HEIGHT_CAP: i16 = 700;
pub const HEIGHT_X: i16 = 500;

/// The height (and the width across a vertical line) of [`height_font`]'s ideographic character
/// face, in ems.
pub const HEIGHT_ICF: f64 = 0.9;

/// The family of [`height_outside_font`].
pub const HEIGHT_OUTSIDE_FAMILY: &str = "Heightoutsidetest Sans";

/// The cap height and x height [`height_outside_font`] gives, in font units (1,000 to the em):
/// 2.5 em and 0.05 em, outside the 0.1 to 2 ems a font size measures.
pub const HEIGHT_OUTSIDE_CAP: i16 = 2500;
pub const HEIGHT_OUTSIDE_X: i16 = 50;

/// The bundled Source Sans 3 Regular as family [`HEIGHT_FAMILY`], with the cap height
/// [`HEIGHT_CAP`] and x height [`HEIGHT_X`] in its OS/2 table and a `BASE` table whose Han
/// baselines put the ideographic character face [`HEIGHT_ICF`] em high inside the em box (`ideo`
/// -120, `idtp` 880, `icfb` -70, `icft` 830). Without `heights`: family [`HEIGHTLESS_FAMILY`],
/// with a version 1 OS/2 table, which holds neither height, and no `BASE` table. `None` when it
/// can't be built.
pub fn height_font(heights: bool) -> Option<Vec<u8>> {
    if heights { heights_font(HEIGHT_FAMILY, Some((HEIGHT_X, HEIGHT_CAP)), true) } else { heights_font(HEIGHTLESS_FAMILY, None, false) }
}

/// The bundled Source Sans 3 Regular as family [`HEIGHT_OUTSIDE_FAMILY`], with the cap height
/// [`HEIGHT_OUTSIDE_CAP`] and x height [`HEIGHT_OUTSIDE_X`] in its OS/2 table and no `BASE`
/// table. `None` when it can't be built.
pub fn height_outside_font() -> Option<Vec<u8>> {
    heights_font(HEIGHT_OUTSIDE_FAMILY, Some((HEIGHT_OUTSIDE_X, HEIGHT_OUTSIDE_CAP)), false)
}

/// The family of [`numberless_font`].
pub const NUMBERLESS_FAMILY: &str = "Numberlesstest Sans";

/// The bundled Source Sans 3 Regular as family [`NUMBERLESS_FAMILY`], without its OS/2 and `post`
/// tables, so it gives none of the numbers Show Similar Fonts compares faces by. `None` when it
/// can't be built.
pub fn numberless_font() -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let full = format!("{NUMBERLESS_FAMILY} Regular");
    let postscript = format!("{}-Regular", NUMBERLESS_FAMILY.replace(' ', ""));
    let name = name_table(&[(1, NUMBERLESS_FAMILY), (2, "Regular"), (4, &full), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if builder.contains(tag) || tag == Tag::new(b"OS/2") || tag == Tag::new(b"post") {
            continue;
        }
        builder.add_raw(tag, font.table_data(r.tag())?.as_bytes().to_vec());
    }
    Some(builder.build())
}

/// The bundled Source Sans 3 Regular as `family`: with the x height and cap height `heights` in
/// its OS/2 table, else a version 1 OS/2 table, which holds neither; with `base`, the `BASE`
/// table of [`height_font`].
fn heights_font(family: &str, heights: Option<(i16, i16)>, base: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::base::{Axis, Base, BaseCoord, BaseScript, BaseScriptList, BaseScriptRecord, BaseTagList, BaseValues};

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    if base {
        let tags = BaseTagList::new([b"icfb", b"icft", b"ideo", b"idtp"].map(Tag::new).to_vec());
        let values = BaseValues::new(2, [-70, 830, -120, 880].map(BaseCoord::format_1).to_vec());
        let hani = BaseScriptRecord::new(Tag::new(b"hani"), BaseScript::new(Some(values), None, vec![]));
        let axis = Axis::new(Some(tags), BaseScriptList::new(vec![hani]));
        builder.add_table(&Base::new(Some(axis), None)).ok()?;
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if builder.contains(tag) {
            continue;
        }
        let mut data = font.table_data(r.tag())?.as_bytes().to_vec();
        if tag == Tag::new(b"OS/2") {
            if let Some((x, cap)) = heights {
                // sxHeight and sCapHeight, at bytes 86 and 88 of a version 2 or later table.
                data.get_mut(86..90)?.copy_from_slice(&[x.to_be_bytes(), cap.to_be_bytes()].concat());
            } else {
                // Version 1 ends before sxHeight.
                data.truncate(86);
                data.get_mut(0..2)?.copy_from_slice(&1_u16.to_be_bytes());
            }
        }
        builder.add_raw(tag, data);
    }
    Some(builder.build())
}

/// The family of [`vertical_punctuation_font`].
pub const VERTICAL_PUNCTUATION_FAMILY: &str = "Punctuationtest Sans";

/// A test-only cmap over bundled Source Sans 3: fullwidth !/? use the ASCII glyphs,
/// 「 uses L and ー uses a hyphen. Optionally `vert` substitutes I/J for !/?, so tests
/// exercise both nominal fallbacks and actual vertical substitutions without OS fonts.
pub fn vertical_punctuation_font(alternates: bool) -> Option<Vec<u8>> {
    punctuation_font(alternates, '!')
}

/// [`vertical_punctuation_font`] without vertical forms. It draws ！ by default with the glyph of I, the one that
/// the other font has for a column.
pub fn upright_punctuation_font() -> Option<Vec<u8>> {
    punctuation_font(false, 'I')
}

/// [`vertical_punctuation_font`] with the glyph of `exclamation` for ！.
fn punctuation_font(alternates: bool, exclamation: char) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{Gsub, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping =
        [('！', exclamation), ('？', '?'), ('「', 'L'), ('ー', '-'), ('!', '!'), ('?', '?'), ('I', 'I'), ('J', 'J'), ('L', 'L'), ('-', '-')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = VERTICAL_PUNCTUATION_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Punctuationtest Sans Regular"), (6, "PunctuationtestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    if alternates {
        let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
        let mut pairs = [(gid('!')?, gid('I')?), (gid('?')?, gid('J')?)];
        pairs.sort_by_key(|p| p.0);
        let coverage = CoverageFormat1::new(pairs.iter().map(|p| p.0).collect());
        let subst = SingleSubstFormat2::new(coverage.into(), pairs.iter().map(|p| p.1).collect());
        let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0])), vec![]))]);
        let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"vert"), Feature::new(None, vec![0]))]);
        let lookups = SubstitutionLookupList::new(vec![SubstitutionLookup::Single(Lookup::new(Default::default(), vec![subst.into()]))]);
        builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GSUB") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`tall_punctuation_font`].
pub const TALL_PUNCTUATION_FAMILY: &str = "Tallpunctuationtest Sans";

/// [`vertical_punctuation_font`] with its vertical forms as family [`TALL_PUNCTUATION_FAMILY`], with
/// vertical metrics (`vhea`, `vmtx`, `VORG`): every glyph is 1.4 em down the column, its vertical origin
/// 1.1 em above the baseline. `None` when it can't be built.
pub fn tall_punctuation_font() -> Option<Vec<u8>> {
    let base = vertical_punctuation_font(true)?;
    let glyphs = skrifa::FontRef::new(&base).ok()?.maxp().ok()?.num_glyphs();
    let words = |values: &[i16]| values.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
    // vhea 1.1: ascent and descent across the column, the tallest advance and extent, the caret's rise, and
    // one metric that all glyphs share.
    let vhea = words(&[1, 0x1000, 500, -500, 0, 1400, 0, 0, 1400, 1, 0, 0, 0, 0, 0, 0, 0, 1]);
    // vmtx: that advance, then a top side bearing for each glyph.
    let mut vmtx = words(&[1400]);
    vmtx.resize(2 + 2 * usize::from(glyphs), 0);
    // VORG 1.0: the origin of all glyphs.
    let vorg = words(&[1, 0, 1100, 0]);
    let family = TALL_PUNCTUATION_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Tallpunctuationtest Sans Regular"), (6, "TallpunctuationtestSans-Regular")])?;
    with_tables(&base, &[(b"name", Some(name)), (b"vhea", Some(vhea)), (b"vmtx", Some(vmtx)), (b"VORG", Some(vorg))])
}

/// The family of [`full_width_font`].
pub const FULL_WIDTH_FAMILY: &str = "Fullwidthtest Sans";

/// The ideographs and Japanese punctuation [`full_width_font`] sets one em wide.
pub const FULL_WIDTH_CHARS: &str = "一二三四五六「」、。・";

/// A test-only cmap over bundled Source Sans 3: [`FULL_WIDTH_CHARS`] use the one-em-wide glyph of
/// U+2318, so Japanese composition is tested without OS fonts; Latin letters and the space keep
/// their own glyphs.
pub fn full_width_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let wide = write_fonts::types::GlyphId::new(charmap.map('\u{2318}')?.to_u32());
    let latin = ('A'..='Z').chain('a'..='z').chain([' ']);
    let mut mappings: Vec<(char, write_fonts::types::GlyphId)> = FULL_WIDTH_CHARS.chars().map(|c| (c, wide)).collect();
    for c in latin {
        mappings.push((c, write_fonts::types::GlyphId::new(charmap.map(c)?.to_u32())));
    }
    let cmap = Cmap::from_mappings(mappings).ok()?;
    let name = name_table(&[(1, FULL_WIDTH_FAMILY), (2, "Regular"), (4, "Fullwidthtest Sans Regular"), (6, "FullwidthtestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GSUB") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`repeat_mark_font`].
pub const REPEAT_MARK_FAMILY: &str = "Repeattest Sans";

/// The Japanese characters [`repeat_mark_font`] maps, each to the glyph of the Latin capital beside
/// it: an ideograph, the repeat marks, kana with and without their voicing marks, and the combining
/// voicing mark (U+3099), so that a repeat mark followed by it is shaped in this font and not in a
/// fallback font that also has both characters (craft-fonts' Japanese faces).
pub const REPEAT_MARK_CHARS: [(char, char); 12] = [
    ('時', 'A'),
    ('々', 'B'),
    ('す', 'C'),
    ('ず', 'D'),
    ('ゝ', 'E'),
    ('ゞ', 'F'),
    ('サ', 'G'),
    ('ザ', 'H'),
    ('ヽ', 'I'),
    ('ヾ', 'J'),
    ('あ', 'K'),
    ('\u{3099}', 'L'),
];

/// A test-only cmap over bundled Source Sans 3: each of [`REPEAT_MARK_CHARS`] uses the glyph of its
/// Latin capital, so the glyph drawn for a repeat mark tells which character was drawn; the space
/// keeps its own glyph.
pub fn repeat_mark_font() -> Option<Vec<u8>> {
    repeat_font(REPEAT_MARK_FAMILY, &REPEAT_MARK_CHARS)
}

/// The family of [`rare_repeat_mark_font`].
pub const RARE_REPEAT_MARK_FAMILY: &str = "Raretest Sans";

/// [`repeat_mark_font`] for tests that add it to the shared [`crate::FontDb::global`]: it maps
/// only 龘 (to the glyph of A) and 々 (to the glyph of B), characters no other text in those tests
/// uses, so other tests' Japanese text does not fall back to it.
pub fn rare_repeat_mark_font() -> Option<Vec<u8>> {
    repeat_font(RARE_REPEAT_MARK_FAMILY, &[('龘', 'A'), ('々', 'B')])
}

/// The family of [`symbols_font`].
pub const SYMBOLS_FAMILY: &str = "Symbolstest Sans";

/// The characters of [`symbols_font`] that Unicode stands upright in vertical type: infinity,
/// therefore, eject, a Bopomofo tone mark, a Canadian syllable, a Tangut ideograph, an archaic
/// kana, a private use character, a geta mark, and an ideographic comma and a fullwidth full stop
/// without vertical forms.
pub const UPRIGHT_SYMBOLS: [char; 11] = ['∞', '∴', '⏏', '˪', 'ᐁ', '\u{17000}', '\u{1B001}', '\u{F0000}', '〓', '、', '．'];

/// The characters of [`symbols_font`] that lie on their side: a sum, not equal to, and a musical
/// format control, which draws nothing.
pub const SIDEWAYS_SYMBOLS: [char; 3] = ['∑', '≠', '\u{1D173}'];

/// A test-only cmap over bundled Source Sans 3: [`UPRIGHT_SYMBOLS`] and [`SIDEWAYS_SYMBOLS`] use the
/// glyph of F, so vertical type is tested without OS fonts.
pub fn symbols_font() -> Option<Vec<u8>> {
    let chars: Vec<(char, char)> = UPRIGHT_SYMBOLS.into_iter().chain(SIDEWAYS_SYMBOLS).map(|c| (c, 'F')).collect();
    repeat_font(SYMBOLS_FAMILY, &chars)
}

/// A font named `family` over bundled Source Sans 3 whose cmap maps each of `chars` to the glyph of
/// the Latin capital beside it, and the space to its own glyph.
fn repeat_font(family: &str, chars: &[(char, char)]) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mut mappings: Vec<(char, write_fonts::types::GlyphId)> = Vec::new();
    for &(c, latin) in chars.iter().chain(&[(' ', ' ')]) {
        mappings.push((c, write_fonts::types::GlyphId::new(charmap.map(latin)?.to_u32())));
    }
    let cmap = Cmap::from_mappings(mappings).ok()?;
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GSUB") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The families [`thai_font`] can be named, two fonts that set Thai.
pub const THAI_FAMILY: &str = "Thaitest Sans";
pub const THAI_OTHER_FAMILY: &str = "Thaiothertest Sans";

/// Bundled Source Sans 3 Regular as `family`, with a cmap that maps ก and า to the glyphs of A and
/// B beside the Latin letters and the space. With `claimed`, its OS/2 table has the Thai Unicode
/// range (bit 24) set; without, neither that range nor the Thai code page (bit 16). `None` when it
/// can't be built.
pub fn thai_font(family: &str, claimed: bool) -> Option<Vec<u8>> {
    thai_font_with(family, claimed, &[])
}

/// The family of [`thai_mark_font`].
pub const THAI_MARK_FAMILY: &str = "Thaimarktest Sans";

/// [`thai_font`] as family [`THAI_MARK_FAMILY`], which also maps the tone mark mai tho (U+0E49) to the
/// glyph of the combining acute accent and keeps Source Sans 3's `GPOS` table. `None` when it can't be
/// built.
pub fn thai_mark_font() -> Option<Vec<u8>> {
    thai_font_with(THAI_MARK_FAMILY, true, &[('\u{0E49}', '\u{0301}')])
}

/// The family of [`thai_variable_font`].
pub const THAI_VARIABLE_FAMILY: &str = "Thaivaritest Sans";

/// [`variable_font`] as family [`THAI_VARIABLE_FAMILY`] with the characters of [`thai_mark_font`]. With
/// `varies`, its `GDEF` table is of version 1.3 and has nothing but an empty variation store of one
/// axis, at byte 18, as a font does whose mark positions change along the axis. `None` when it can't be
/// built.
pub fn thai_variable_font(varies: bool) -> Option<Vec<u8>> {
    // The same glyph ids: both are Source Sans 3 Regular.
    let thai = thai_mark_font()?;
    let cmap = skrifa::FontRef::new(&thai).ok()?.table_data(skrifa::Tag::new(b"cmap"))?.as_bytes().to_vec();
    let mut changes: Vec<(&[u8; 4], Option<Vec<u8>>)> = vec![(b"cmap", Some(cmap))];
    if varies {
        let mut gdef = vec![0, 1, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 18];
        gdef.extend([0, 1, 0, 0, 0, 8, 0, 0, 0, 1, 0, 0]);
        changes.push((b"GDEF", Some(gdef)));
    }
    with_tables(&variable_font_with(THAI_VARIABLE_FAMILY, *b"wght")?, &changes)
}

/// [`thai_font`], with the first character of each of `more` mapped to the glyph of the second.
fn thai_font_with(family: &str, claimed: bool, more: &[(char, char)]) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let glyph = |c| Some(write_fonts::types::GlyphId::new(charmap.map(c)?.to_u32()));
    let mut mappings: Vec<(char, write_fonts::types::GlyphId)> = vec![('\u{0E01}', glyph('A')?), ('\u{0E32}', glyph('B')?)];
    for c in ('A'..='Z').chain('a'..='z').chain([' ']) {
        mappings.push((c, glyph(c)?));
    }
    for (c, drawn_as) in more {
        mappings.push((*c, glyph(*drawn_as)?));
    }
    let cmap = Cmap::from_mappings(mappings).ok()?;
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag == Tag::new(b"GSUB") || builder.contains(tag) {
            continue;
        }
        let mut data = font.table_data(r.tag())?.as_bytes().to_vec();
        if tag == Tag::new(b"OS/2") {
            // ulUnicodeRange1 at bytes 42 to 46, ulCodePageRange1 at bytes 78 to 82.
            let ranges = u32::from_be_bytes(data.get(42..46)?.try_into().ok()?);
            let ranges = if claimed { ranges | 1 << 24 } else { ranges & !(1 << 24) };
            data.get_mut(42..46)?.copy_from_slice(&ranges.to_be_bytes());
            let pages = u32::from_be_bytes(data.get(78..82)?.try_into().ok()?) & !(1 << 16);
            data.get_mut(78..82)?.copy_from_slice(&pages.to_be_bytes());
        }
        builder.add_raw(tag, data);
    }
    Some(builder.build())
}

/// The family of [`half_form_font`].
pub const HALF_FORM_FAMILY: &str = "Halftest Sans";

/// A test-only cmap over bundled Source Sans 3: Devanagari Ka uses K, the halant uses a period, Ssa
/// uses S and the zero width joiner uses the space. The `GSUB` table lists the `dev2` script either
/// way. With `half`, its `half` feature substitutes k for K followed by the period (Ka's half form);
/// without it, the script has no features and Ka has no half form. `None` when it can't be built.
pub fn half_form_font(half: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping = [('क', 'K'), ('\u{094D}', '.'), ('ष', 'S'), ('\u{200D}', ' ')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = HALF_FORM_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Halftest Sans Regular"), (6, "HalftestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    let (features, lookups) = if half {
        let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
        let coverage = CoverageFormat1::new(vec![gid('K')?]);
        let subst = LigatureSubstFormat1::new(coverage.into(), vec![LigatureSet::new(vec![Ligature::new(gid('k')?, vec![gid('.')?])])]);
        let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"half"), Feature::new(None, vec![0]))]);
        let lookups = SubstitutionLookupList::new(vec![SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![subst]))]);
        (features, lookups)
    } else {
        (FeatureList::new(vec![]), SubstitutionLookupList::new(vec![]))
    };
    let langsys = LangSys::new(if half { vec![0] } else { vec![] });
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"dev2"), Script::new(Some(langsys), vec![]))]);
    builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`conjunct_font`].
pub const CONJUNCT_FAMILY: &str = "Conjuncttest Sans";

/// A test-only cmap over bundled Source Sans 3: Devanagari Ka uses K, the halant uses a period and
/// the vowel sign I (drawn before its syllable) uses i; Gujarati Ka, virama and vowel sign I use the
/// same glyphs. The `GSUB` table's `dev2` and `gjr2` scripts have an
/// `aalt` single substitution of K by k and a `salt` one of K by i, which list k and the vowel
/// sign's glyph as alternates of Ka, and a `half` ligature of K and the period into k (Ka's half
/// form). Family [`CONJUNCT_FAMILY`]. `None` when it can't be built.
pub fn conjunct_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{
        Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping = [('क', 'K'), ('\u{094D}', '.'), ('\u{093F}', 'i'), ('ક', 'K'), ('\u{0ACD}', '.'), ('\u{0ABF}', 'i')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = CONJUNCT_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Conjuncttest Sans Regular"), (6, "ConjuncttestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let ka = gid('K')?;
    let aalt = SingleSubstFormat2::new(CoverageFormat1::new(vec![ka]).into(), vec![gid('k')?]);
    let half =
        LigatureSubstFormat1::new(CoverageFormat1::new(vec![ka]).into(), vec![LigatureSet::new(vec![Ligature::new(gid('k')?, vec![gid('.')?])])]);
    let salt = SingleSubstFormat2::new(CoverageFormat1::new(vec![ka]).into(), vec![gid('i')?]);
    // Features sorted by tag, as OpenType requires: `aalt`, `half`, then `salt`.
    let features = FeatureList::new(vec![
        FeatureRecord::new(Tag::new(b"aalt"), Feature::new(None, vec![0])),
        FeatureRecord::new(Tag::new(b"half"), Feature::new(None, vec![1])),
        FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![2])),
    ]);
    let lookups = SubstitutionLookupList::new(vec![
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![aalt.into()])),
        SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![half])),
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![salt.into()])),
    ]);
    let langsys = || Script::new(Some(LangSys::new(vec![0, 1, 2])), vec![]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"dev2"), langsys()), ScriptRecord::new(Tag::new(b"gjr2"), langsys())]);
    builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`matra_font`].
pub const MATRA_FAMILY: &str = "Matratest Sans";

/// A test-only cmap over bundled Source Sans 3: Devanagari Ka uses a, the vowel sign I (drawn
/// before its consonant) uses i and the nukta uses the period. The `GSUB` table's `dev2` script has
/// a `nukt` ligature of Ka and the nukta into N, a `salt` single substitution of Ka by b, and an
/// `ss01` ligature of the vowel sign and Ka, in the order they are drawn, into U. Family
/// [`MATRA_FAMILY`]. `None` when it can't be built.
pub fn matra_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{
        Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping = [('क', 'a'), ('\u{093F}', 'i'), ('\u{093C}', '.')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = MATRA_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Matratest Sans Regular"), (5, "Version 1.000"), (6, "MatratestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let ka = gid('a')?;
    let ligature = LigatureSet::new(vec![Ligature::new(gid('N')?, vec![gid('.')?])]);
    let nukt = LigatureSubstFormat1::new(CoverageFormat1::new(vec![ka]).into(), vec![ligature]);
    let salt = SingleSubstFormat2::new(CoverageFormat1::new(vec![ka]).into(), vec![gid('b')?]);
    let signed = LigatureSet::new(vec![Ligature::new(gid('U')?, vec![ka])]);
    let ss01 = LigatureSubstFormat1::new(CoverageFormat1::new(vec![gid('i')?]).into(), vec![signed]);
    // Features sorted by tag, as OpenType requires: `nukt`, `salt`, then `ss01`.
    let features = FeatureList::new(vec![
        FeatureRecord::new(Tag::new(b"nukt"), Feature::new(None, vec![0])),
        FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![1])),
        FeatureRecord::new(Tag::new(b"ss01"), Feature::new(None, vec![2])),
    ]);
    let lookups = SubstitutionLookupList::new(vec![
        SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![nukt])),
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![salt.into()])),
        SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![ss01])),
    ]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"dev2"), Script::new(Some(LangSys::new(vec![0, 1, 2])), vec![]))]);
    builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`lam_alef_font`] whose lam-alef ligature is in `feature`.
pub fn lam_alef_family(feature: &[u8; 4]) -> &'static str {
    match feature {
        b"liga" => "Lamtest Liga",
        b"rlig" => "Lamtest Rlig",
        _ => "Lamtest Other",
    }
}

/// The glyph [`lam_alef_font`]'s `salt` gives its lam + alef ligature (H): M.
pub const LAM_ALEF_SALT: char = 'M';

/// A test-only Arabic cmap over bundled Source Sans 3: lam uses l, alef I, alef with hamza above
/// J, beh b and fatha the combining acute (a mark in the font's `GDEF`). The `GSUB` table's `arab`
/// script has one ligature lookup, under `feature`, that skips marks and joins lam + alef into H
/// and lam + alef with hamza above into K, and a `salt` lookup that turns H into
/// [`LAM_ALEF_SALT`]. Older fonts put the mandatory lam-alef ligature in `liga` rather than
/// `rlig`; this builds either, without an OS font. `None` when it can't be built.
pub fn lam_alef_font(feature: &[u8; 4]) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{
        Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{
        CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, LookupFlag, Script, ScriptList, ScriptRecord,
    };
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping = [('\u{0644}', 'l'), ('\u{0627}', 'I'), ('\u{0623}', 'J'), ('\u{0628}', 'b'), ('\u{064E}', '\u{0301}')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = lam_alef_family(feature);
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let coverage = CoverageFormat1::new(vec![gid('l')?]);
    let ligatures = vec![Ligature::new(gid('H')?, vec![gid('I')?]), Ligature::new(gid('K')?, vec![gid('J')?])];
    let subst = LigatureSubstFormat1::new(coverage.into(), vec![LigatureSet::new(ligatures)]);
    let salt = SingleSubstFormat2::new(CoverageFormat1::new(vec![gid('H')?]).into(), vec![gid(LAM_ALEF_SALT)?]);
    // Features sorted by tag, as OpenType requires: `liga` / `rlig`, then `salt`.
    let features = FeatureList::new(vec![
        FeatureRecord::new(Tag::new(feature), Feature::new(None, vec![0])),
        FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![1])),
    ]);
    let lookups = SubstitutionLookupList::new(vec![
        SubstitutionLookup::Ligature(Lookup::new(LookupFlag::IGNORE_MARKS, vec![subst])),
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![salt.into()])),
    ]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"arab"), Script::new(Some(LangSys::new(vec![0, 1])), vec![]))]);
    builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`tatweel_font`].
pub const TATWEEL_FAMILY: &str = "Tatweeltest Sans";

/// A test-only Arabic cmap over bundled Source Sans 3, without Arabic shaping: beh uses b, teh t,
/// dal d, the tatweel the hyphen and the space the space, so that a justified line takes kashidas
/// without an OS font. `None` when it can't be built.
pub fn tatweel_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping = [(' ', ' '), ('\u{0628}', 'b'), ('\u{062A}', 't'), ('\u{062F}', 'd'), ('\u{0640}', '-')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let full = format!("{TATWEEL_FAMILY} Regular");
    let postscript = format!("{}-Regular", TATWEEL_FAMILY.replace(' ', ""));
    let name = name_table(&[(1, TATWEEL_FAMILY), (2, "Regular"), (4, &full), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`alternates_font`] with an `aalt` feature, and without one.
pub fn alternates_family(aalt: bool) -> &'static str {
    if aalt { "Alttest Sans" } else { "Alttest Sans Noaalt" }
}

/// Four glyphs of the bundled Source Sans 3 Regular that its `cmap` maps no character to, the
/// lowest ids first: the unencoded alternates of [`alternates_font`]. `None` when there are not
/// four.
pub fn unencoded_glyphs() -> Option<[u32; 4]> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let mapped: std::collections::HashSet<u32> = font.charmap().mappings().map(|(_, g)| g.to_u32()).collect();
    let glyphs = u32::from(font.maxp().ok()?.num_glyphs());
    let found: Vec<u32> = (1..glyphs).filter(|g| !mapped.contains(g)).take(4).collect();
    found.try_into().ok()
}

/// The family of [`crowded_alternates_font`].
pub const CROWDED_ALTERNATES_FAMILY: &str = "Crowdtest Sans";

/// The bundled Source Sans 3 Regular, its `cmap` kept, with a `GSUB` table whose 17 `cv01` feature
/// records each list a single substitution of `a` by `c` 256 times, followed by a `salt` record
/// whose single substitution gives `b`. Family [`CROWDED_ALTERNATES_FAMILY`]. `None` when it can't
/// be built.
pub fn crowded_alternates_font() -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{Gsub, SingleSubst, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let family = CROWDED_ALTERNATES_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Crowdtest Sans Regular"), (5, "Version 1.000"), (6, "CrowdtestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let a = gid('a')?;
    let single = |to: GlyphId16| {
        SubstitutionLookup::Single(Lookup::new(
            Default::default(),
            vec![SingleSubst::from(SingleSubstFormat2::new(CoverageFormat1::new(vec![a]).into(), vec![to]))],
        ))
    };
    let lookups = SubstitutionLookupList::new(vec![single(gid('c')?), single(gid('b')?)]);
    let mut records: Vec<FeatureRecord> = (0..17).map(|_| FeatureRecord::new(Tag::new(b"cv01"), Feature::new(None, vec![0; 256]))).collect();
    records.push(FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![1])));
    let indices = (0..records.len() as u16).collect();
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(indices)), vec![]))]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The bundled Source Sans 3 Regular, its `cmap` kept, with a `GSUB` table of alternates for `a`
/// and nothing else. With [`unencoded_glyphs`] `[u1, u2, u3, u4]`: `aalt` (alternate
/// substitution) lists a, u1 and b; `cv01` (single substitution) gives c; `salt` (single) gives b;
/// `smcp` (single) gives d; `ss01` (single, a glyph-id delta) gives u2; `ss02` (single, in an
/// extension lookup) gives u4; and `swsh` (alternate substitution) lists u3 and u1. Without `aalt`
/// the font has the others only. Family [`alternates_family`]. `None` when it can't be built.
pub fn alternates_font(aalt: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, ExtensionSubstFormat1, ExtensionSubtable, Gsub, SingleSubst, SingleSubstFormat1, SingleSubstFormat2,
        SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let family = alternates_family(aalt);
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (5, "Version 1.000"), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    let id = |g: u32| Some(GlyphId16::new(u16::try_from(g).ok()?));
    let gid = |c| id(charmap.map(c)?.to_u32());
    let [u1, u2, u3, u4] = unencoded_glyphs()?.map(id);
    let (u1, u2, u3, u4, a) = (u1?, u2?, u3?, u4?, gid('a')?);
    let cover = || CoverageFormat1::new(vec![a]);
    let single = |to: GlyphId16| SingleSubst::from(SingleSubstFormat2::new(cover().into(), vec![to]));
    let lookup = |subtable: SingleSubst| SubstitutionLookup::Single(Lookup::new(Default::default(), vec![subtable]));
    let alternates = |set: Vec<GlyphId16>| {
        SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![AlternateSubstFormat1::new(cover().into(), vec![AlternateSet::new(set)])]))
    };
    let delta = i16::try_from(i32::from(u2.to_u16()) - i32::from(a.to_u16())).ok()?;
    let extension = ExtensionSubtable::Single(ExtensionSubstFormat1::new(1, single(u4)));
    // Lookups: 0 aalt, 1 cv01, 2 salt, 3 smcp, 4 ss01, 5 ss02, 6 swsh.
    let lookups = SubstitutionLookupList::new(vec![
        alternates(vec![a, u1, gid('b')?]),
        lookup(single(gid('c')?)),
        lookup(single(gid('b')?)),
        lookup(single(gid('d')?)),
        lookup(SingleSubst::from(SingleSubstFormat1::new(cover().into(), delta))),
        SubstitutionLookup::Extension(Lookup::new(Default::default(), vec![extension])),
        alternates(vec![u3, u1]),
    ]);
    // Features sorted by tag, as OpenType requires.
    let tags: [&[u8; 4]; 7] = [b"aalt", b"cv01", b"salt", b"smcp", b"ss01", b"ss02", b"swsh"];
    let records: Vec<FeatureRecord> = tags
        .iter()
        .zip(0u16..)
        .filter(|(t, _)| aalt || **t != b"aalt")
        .map(|(t, i)| FeatureRecord::new(Tag::new(t), Feature::new(None, vec![i])))
        .collect();
    let indices = (0..records.len() as u16).collect();
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(indices)), vec![]))]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`capped_candidates_font`].
pub const CAPPED_CANDIDATES_FAMILY: &str = "Captest Sans";

/// The bundled Source Sans 3 Regular, its `cmap` kept, with a `GSUB` table for `a` of an `aalt`
/// alternate substitution that lists `b` 512 times (the longest set read: 512 values to try) and a
/// `salt` single substitution that gives `c`. With `emptied`, `aalt` also takes `b` away, so that
/// none of its values leaves a glyph. Family [`CAPPED_CANDIDATES_FAMILY`]. `None` when it can't be
/// built.
pub fn capped_candidates_font(emptied: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, MultipleSubstFormat1, Sequence, SingleSubst, SingleSubstFormat2, SubstitutionLookup,
        SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let name =
        name_table(&[(1, CAPPED_CANDIDATES_FAMILY), (2, "Regular"), (4, "Captest Sans Regular"), (5, "Version 1.000"), (6, "CaptestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let a = gid('a')?;
    let cover = || CoverageFormat1::new(vec![a]);
    let alternates = AlternateSubstFormat1::new(cover().into(), vec![AlternateSet::new(vec![gid('b')?; 512])]);
    let salt = SingleSubst::from(SingleSubstFormat2::new(cover().into(), vec![gid('c')?]));
    let empty = MultipleSubstFormat1::new(CoverageFormat1::new(vec![gid('b')?]).into(), vec![Sequence::new(vec![])]);
    let lookups = SubstitutionLookupList::new(vec![
        SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![alternates])),
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![salt])),
        SubstitutionLookup::Multiple(Lookup::new(Default::default(), vec![empty])),
    ]);
    let aalt = if emptied { vec![0, 2] } else { vec![0] };
    let records =
        vec![FeatureRecord::new(Tag::new(b"aalt"), Feature::new(None, aalt)), FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![1]))];
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0, 1])), vec![]))]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`substitutions_in_text_font`].
pub const SUBSTITUTIONS_IN_TEXT_FAMILY: &str = "Intexttest Sans";

/// The bundled Source Sans 3 Regular, its `cmap` kept, with a `GSUB` table whose glyphs depend on
/// the text: `calt` gives `C` for an `a` before `b`, `dlig` joins `f` + `i` into `W` and
/// after that `j` + `f` into `R`, `liga` joins `c` + `b` into `V`, `ss03` gives an `a` before `x` an
/// alternate of the set `a`, `D`, `E`, `ss04` joins `d` + `i` into `U`, and both `liga` and `dlig`
/// join `g` + `i` into `T`. `ss05` gives an `a` before `x` an alternate of the set `D`, `E`, `D`,
/// `F`, and a `d` before `i` that `ss04` leaves apart the glyph `G` when a `y` comes first. `liga`
/// joins `q` and a combining acute into `Q`, both `liga` and `dlig` join `h` and the acute into `H`,
/// `salt` gives a `q` the glyph `S`, and `cv01` gives a `Q` the glyph `Y`. The last `dlig` lookup joins
/// `c` + `b` + `i` into `K` when `liga` is off. The family is [`SUBSTITUTIONS_IN_TEXT_FAMILY`].
/// The function returns `None` when the font cannot be built.
pub fn substitutions_in_text_font() -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SingleSubst, SingleSubstFormat2, SubstitutionLookup,
        SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{
        ChainedSequenceContext, ChainedSequenceContextFormat3, CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script,
        ScriptList, ScriptRecord, SequenceLookupRecord,
    };
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let family = SUBSTITUTIONS_IN_TEXT_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Intexttest Sans Regular"), (5, "Version 1.000"), (6, "IntexttestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let cover = |c| Some(CoverageFormat1::new(vec![gid(c)?]));
    let ligature = |first, rest: &[char], to| {
        let rest = rest.iter().copied().map(gid).collect::<Option<Vec<_>>>()?;
        let set = LigatureSet::new(vec![Ligature::new(gid(to)?, rest)]);
        Some(SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![LigatureSubstFormat1::new(cover(first)?.into(), vec![set])])))
    };
    // Lookup `nested` on `on` between the glyphs of `last` and `next`.
    let between = |last: Option<char>, on, next, nested| {
        let last = last.map(|c| Some(cover(c)?.into())).into_iter().collect::<Option<Vec<_>>>()?;
        let records = vec![SequenceLookupRecord::new(0, nested)];
        let context = ChainedSequenceContextFormat3::new(last, vec![cover(on)?.into()], vec![cover(next)?.into()], records);
        Some(ChainedSequenceContext::from(context).into())
    };
    let contexts = |contexts| SubstitutionLookup::ChainContextual(Lookup::new(Default::default(), contexts));
    let single = |from, to| {
        let single = SingleSubst::from(SingleSubstFormat2::new(cover(from)?.into(), vec![gid(to)?]));
        Some(SubstitutionLookup::Single(Lookup::new(Default::default(), vec![single])))
    };
    let alternates = |set: &str| {
        let set = AlternateSet::new(set.chars().map(gid).collect::<Option<Vec<_>>>()?);
        Some(SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![AlternateSubstFormat1::new(cover('a')?.into(), vec![set])])))
    };
    // No feature lists lookups 6, 7, 10 and 11: only the contexts reach them.
    let lookups = SubstitutionLookupList::new(vec![
        contexts(vec![between(None, 'a', 'b', 6)?]),
        ligature('f', &['i'], 'W')?,
        ligature('c', &['b'], 'V')?,
        contexts(vec![between(None, 'a', 'x', 7)?]),
        ligature('d', &['i'], 'U')?,
        ligature('g', &['i'], 'T')?,
        single('a', 'C')?,
        alternates("aDE")?,
        ligature('j', &['f'], 'R')?,
        contexts(vec![between(None, 'a', 'x', 10)?, between(Some('y'), 'd', 'i', 11)?]),
        alternates("DEDF")?,
        single('d', 'G')?,
        ligature('q', &['\u{301}'], 'Q')?,
        ligature('h', &['\u{301}'], 'H')?,
        single('q', 'S')?,
        single('Q', 'Y')?,
        ligature('c', &['b', 'i'], 'K')?,
    ]);
    let record = |tag, lookups: &[u16]| FeatureRecord::new(Tag::new(tag), Feature::new(None, lookups.to_vec()));
    let records = vec![
        record(b"calt", &[0]),
        record(b"cv01", &[15]),
        record(b"dlig", &[1, 5, 8, 13, 16]),
        record(b"liga", &[2, 5, 12, 13]),
        record(b"salt", &[14]),
        record(b"ss03", &[3]),
        record(b"ss04", &[4]),
        record(b"ss05", &[9]),
    ];
    let script = || Script::new(Some(LangSys::new(vec![0, 1, 2, 3, 4, 5, 6, 7])), vec![]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), script()), ScriptRecord::new(Tag::new(b"latn"), script())]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`limited_search_font`].
pub const LIMITED_SEARCH_FAMILY: &str = "Limittest Sans";

/// The first glyph of the alternates of [`limited_search_font`]: `ss01=1` gives an `a` this glyph,
/// `ss01=16` the 15th after it, `ss02=1` the 16th.
pub const LIMITED_SEARCH_FIRST: u16 = 300;

/// The bundled Source Sans 3 Regular, its `cmap` kept, with a `GSUB` table whose contexts pass the
/// limits of [`crate::alternates_in_context`]. After an `x`, each of `ss01` to `ss20` gives an `a`
/// 16 alternates of its own ([`LIMITED_SEARCH_FIRST`]), and `swsh` gives an `a` or a `c` the glyph
/// `W`. `swsh` also gives an `e` the glyph `D` when an `x` comes 31 or 32 `o` before it or after it.
/// Family [`LIMITED_SEARCH_FAMILY`]. `None` when it can't be built.
pub fn limited_search_font() -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, SingleSubst, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{
        ChainedSequenceContext, ChainedSequenceContextFormat3, CoverageFormat1, CoverageTable, Feature, FeatureList, FeatureRecord, LangSys, Lookup,
        Script, ScriptList, ScriptRecord, SequenceLookupRecord,
    };
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    const SETS: u16 = 20;
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let family = LIMITED_SEARCH_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Limittest Sans Regular"), (5, "Version 1.000"), (6, "LimittestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let (a, c, e) = (gid('a')?, gid('c')?, gid('e')?);
    let cover = |glyphs: &[GlyphId16]| CoverageTable::from(CoverageFormat1::new(glyphs.to_vec()));
    // Lookup `nested` on one of `glyphs` with the glyphs of `before` and `after` around it, the
    // nearest first in both.
    let context = |glyphs: &[GlyphId16], before: &[GlyphId16], after: &[GlyphId16], nested| {
        let around = |side: &[GlyphId16]| side.iter().map(|g| cover(&[*g])).collect::<Vec<_>>();
        let records = vec![SequenceLookupRecord::new(0, nested)];
        ChainedSequenceContext::from(ChainedSequenceContextFormat3::new(around(before), vec![cover(glyphs)], around(after), records))
    };
    let x = gid('x')?;
    // The sets' contexts are lookups 0 to 19 and the swashes' is lookup 20. No feature lists the
    // lookups they call: 21 to 40 for the sets and 41 for the swashes.
    let mut lookups: Vec<SubstitutionLookup> = (0..SETS)
        .map(|set| SubstitutionLookup::ChainContextual(Lookup::new(Default::default(), vec![context(&[a], &[x], &[], SETS + 1 + set).into()])))
        .collect();
    let mut swashes = vec![context(&[a, c], &[x], &[], 2 * SETS + 1).into()];
    for between in [31, 32] {
        let mut far = vec![gid('o')?; between];
        far.push(x);
        swashes.push(context(&[e], &far, &[], 2 * SETS + 1).into());
        swashes.push(context(&[e], &[], &far, 2 * SETS + 1).into());
    }
    lookups.push(SubstitutionLookup::ChainContextual(Lookup::new(Default::default(), swashes)));
    for set in 0..SETS {
        let first = LIMITED_SEARCH_FIRST + 16 * set;
        let glyphs = (first..first + 16).map(GlyphId16::new).collect();
        let alternates = AlternateSubstFormat1::new(cover(&[a]), vec![AlternateSet::new(glyphs)]);
        lookups.push(SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![alternates])));
    }
    let single = SingleSubst::from(SingleSubstFormat2::new(cover(&[a, c, e]), vec![gid('W')?, gid('W')?, gid('D')?]));
    lookups.push(SubstitutionLookup::Single(Lookup::new(Default::default(), vec![single])));
    let mut records: Vec<FeatureRecord> = (0..SETS)
        .map(|set| {
            let n = u8::try_from(set + 1).unwrap_or(0);
            FeatureRecord::new(Tag::new(&[b's', b's', b'0' + n / 10, b'0' + n % 10]), Feature::new(None, vec![set]))
        })
        .collect();
    records.push(FeatureRecord::new(Tag::new(b"swsh"), Feature::new(None, vec![SETS])));
    let script = || Script::new(Some(LangSys::new((0..=SETS).collect())), vec![]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), script()), ScriptRecord::new(Tag::new(b"latn"), script())]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), SubstitutionLookupList::new(lookups))).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`categories_font`].
pub const CATEGORIES_FAMILY: &str = "Categorytest Sans";

/// The bundled Source Sans 3 Regular, its `cmap` kept, with a `GSUB` table of a `liga` ligature of
/// f and i into L, an `onum` alternate substitution of 1 by 7 and 8, an `smcp` single substitution
/// of a by B (a second subtable's substitution of a by C is shadowed by it), an `ss02` single substitution of g by G named "Round Dots" (name id 256), and a
/// `cswh` feature without lookups. Family [`CATEGORIES_FAMILY`]. `None` when it can't be built.
pub fn categories_font() -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SingleSubst, SingleSubstFormat2, SubstitutionLookup,
        SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{
        CoverageFormat1, Feature, FeatureList, FeatureParams, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord, StylisticSetParams,
    };
    use write_fonts::types::GlyphId16;

    let font = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let charmap = font.charmap();
    let name = name_table(&[
        (1, CATEGORIES_FAMILY),
        (2, "Regular"),
        (4, "Categorytest Sans Regular"),
        (6, "CategorytestSans-Regular"),
        (256, "Round Dots"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let cover = |c| Some(CoverageFormat1::new(vec![gid(c)?]));
    let single = |from, to| Some(SingleSubst::from(SingleSubstFormat2::new(cover(from)?.into(), vec![gid(to)?])));
    let liga = LigatureSubstFormat1::new(cover('f')?.into(), vec![LigatureSet::new(vec![Ligature::new(gid('L')?, vec![gid('i')?])])]);
    let onum = AlternateSubstFormat1::new(cover('1')?.into(), vec![AlternateSet::new(vec![gid('7')?, gid('8')?])]);
    let lookups = SubstitutionLookupList::new(vec![
        SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![liga])),
        SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![onum])),
        // The second subtable's substitution of a is never made: the first one covers a.
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![single('a', 'B')?, single('a', 'C')?])),
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![single('g', 'G')?])),
    ]);
    let named = Some(FeatureParams::StylisticSet(StylisticSetParams::new(NameId::new(256))));
    // Features sorted by tag, as OpenType requires.
    let records = vec![
        FeatureRecord::new(Tag::new(b"cswh"), Feature::new(None, vec![])),
        FeatureRecord::new(Tag::new(b"liga"), Feature::new(None, vec![0])),
        FeatureRecord::new(Tag::new(b"onum"), Feature::new(None, vec![1])),
        FeatureRecord::new(Tag::new(b"smcp"), Feature::new(None, vec![2])),
        FeatureRecord::new(Tag::new(b"ss02"), Feature::new(named, vec![3])),
    ];
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0, 1, 2, 3, 4])), vec![]))]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`joining_alternates_font`].
pub const JOINING_ALTERNATES_FAMILY: &str = "Jointest Sans";

/// Beh, teh, noon and alef: the letters [`joining_alternates_font`] maps.
pub const JOINING_LETTERS: [char; 4] = ['\u{0628}', '\u{062A}', '\u{0646}', '\u{0627}'];

/// A test-only Arabic font over the bundled Source Sans 3, whose glyphs stand for the positional
/// forms of beh, teh, noon and alef ([`JOINING_LETTERS`]), each a Latin letter's outline: isolated
/// b t n I, initial B T N, medial v u m, final V U M A (alef joins to the right only). Its `arab`
/// `GSUB` has `init`, `medi` and `fina` single substitutions from the isolated glyphs, `salt`
/// alternate substitutions of the medial teh u (w, x, y: three alternates), of the final teh U
/// (W, X), of the isolated teh t (E) and of the medial beh v (z), and `ss01` single substitutions
/// u to w, U to W, t to E and v to z. A set differs by position, as in a font that draws each
/// letter's alternates for the position they join in. `cv01` gives the medial noon m the glyph d,
/// an alternate that has no style tag. Family [`JOINING_ALTERNATES_FAMILY`]. `None` when it can't
/// be built.
pub fn joining_alternates_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, SingleSubst, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    let font = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let charmap = font.charmap();
    let gid = |c: char| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let family = JOINING_ALTERNATES_FAMILY;
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (5, "Version 1.000"), (6, &postscript)])?;
    let mapping = [(JOINING_LETTERS[0], 'b'), (JOINING_LETTERS[1], 't'), (JOINING_LETTERS[2], 'n'), (JOINING_LETTERS[3], 'I'), (' ', ' ')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    // A single substitution by (glyph, replacement) pairs, sorted by glyph id as coverage needs.
    let single = |pairs: &[(char, char)]| {
        let mut ids = pairs.iter().map(|(from, to)| Some((gid(*from)?, gid(*to)?))).collect::<Option<Vec<_>>>()?;
        ids.sort_by_key(|p| p.0.to_u16());
        let from = ids.iter().map(|p| p.0).collect();
        let to = ids.iter().map(|p| p.1).collect();
        Some(SubstitutionLookup::Single(Lookup::new(
            Default::default(),
            vec![SingleSubst::from(SingleSubstFormat2::new(CoverageFormat1::new(from).into(), to))],
        )))
    };
    let alternates = |sets: &[(char, &[char])]| {
        let mut ids = sets
            .iter()
            .map(|(from, set)| Some((gid(*from)?, set.iter().map(|c| gid(*c)).collect::<Option<Vec<_>>>()?)))
            .collect::<Option<Vec<_>>>()?;
        ids.sort_by_key(|p| p.0.to_u16());
        let from = ids.iter().map(|p| p.0).collect();
        let sets = ids.into_iter().map(|p| AlternateSet::new(p.1)).collect();
        Some(SubstitutionLookup::Alternate(Lookup::new(
            Default::default(),
            vec![AlternateSubstFormat1::new(CoverageFormat1::new(from).into(), sets)],
        )))
    };
    // Lookups: 0 init, 1 medi, 2 fina, 3 salt, 4 ss01, 5 cv01.
    let lookups = SubstitutionLookupList::new(vec![
        single(&[('b', 'B'), ('t', 'T'), ('n', 'N')])?,
        single(&[('b', 'v'), ('t', 'u'), ('n', 'm')])?,
        single(&[('b', 'V'), ('t', 'U'), ('n', 'M'), ('I', 'A')])?,
        alternates(&[('u', &['w', 'x', 'y']), ('U', &['W', 'X']), ('t', &['E']), ('v', &['z'])])?,
        single(&[('u', 'w'), ('U', 'W'), ('t', 'E'), ('v', 'z')])?,
        single(&[('m', 'd')])?,
    ]);
    // Features sorted by tag, as OpenType requires: cv01, fina, init, medi, salt, ss01.
    let records: Vec<FeatureRecord> = [(b"cv01", 5), (b"fina", 2), (b"init", 0), (b"medi", 1), (b"salt", 3), (b"ss01", 4)]
        .into_iter()
        .map(|(tag, lookup)| FeatureRecord::new(Tag::new(tag), Feature::new(None, vec![lookup])))
        .collect();
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"arab"), Script::new(Some(LangSys::new(vec![0, 1, 2, 3, 4, 5])), vec![]))]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`typed_ligatures_font`].
pub const TYPED_LIGATURES_FAMILY: &str = "Typed Ligature Sans";

/// Builds Source Sans 3 Regular with a limited `cmap` and substitutions for ligature spelling and
/// layout tests. Lowercase letters, `/`, `5` and space keep their glyphs. Alef maps to M, bet to N,
/// U+FB00 to F, and `0` to L.
///
/// In `GSUB`, `calt` joins `/m5` into W, W and `x` into V, `jk` into J through a chained
/// contextual rule, and `p u` into P. `dlig` joins `qx` into Q, `vv` into V, and B and B into C.
/// Both `liga` and `hlig` join alef and bet into R. `hlig` also joins `zz` into T. `liga` joins
/// `ff` into F, F and `i` into G, `ll` into L, and L and `i` into I. `smcp` gives B for `b`,
/// `hist` gives B for `e` and D for `d`. `salt` gives E at slot 2 for W and Y for `r`.
/// A contextual rule set joins `rt` into U after a cyclic call. `calt` splits `c` into H
/// and K, and `calt` joins K and `x` into Z and `rs` into X. `sups` gives 1 and, at slot 2, 2 for
/// `g`, and `dlig` joins 2 and 2 into 3. Nothing gives S or U+FFFD.
pub fn typed_ligatures_font(family: &str) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, Ligature, LigatureSet, LigatureSubstFormat1, MultipleSubstFormat1, Sequence, SingleSubst,
        SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{
        ChainedSequenceContext, ChainedSequenceContextFormat3, CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script,
        ScriptList, ScriptRecord, SequenceContext, SequenceContextFormat1, SequenceLookupRecord, SequenceRule, SequenceRuleSet,
    };
    use write_fonts::types::{GlyphId, GlyphId16};

    let font = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let charmap = font.charmap();
    let gid = |c: char| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let full = format!("{family} Regular");
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (5, "Version 1.000"), (6, &postscript)])?;
    let own = ('a'..='z').chain(['/', '5', ' ']).map(|c| (c, c));
    let mappings = own
        .chain([('0', 'L'), ('\u{5D0}', 'M'), ('\u{5D1}', 'N'), ('\u{FB00}', 'F')])
        .map(|(c, source)| Some((c, GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    let ligature = |first: char, rest: &[char], to: char| {
        let rest = rest.iter().map(|c| gid(*c)).collect::<Option<Vec<_>>>()?;
        let set = LigatureSet::new(vec![Ligature::new(gid(to)?, rest)]);
        let table = LigatureSubstFormat1::new(CoverageFormat1::new(vec![gid(first)?]).into(), vec![set]);
        Some(SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![table])))
    };
    let small = SingleSubst::from(SingleSubstFormat2::new(CoverageFormat1::new(vec![gid('b')?]).into(), vec![gid('B')?]));
    let historical = SingleSubst::from(SingleSubstFormat2::new(CoverageFormat1::new(vec![gid('d')?, gid('e')?]).into(), vec![gid('D')?, gid('B')?]));
    let swashes = AlternateSubstFormat1::new(
        CoverageFormat1::new(vec![gid('W')?, gid('r')?]).into(),
        vec![AlternateSet::new(vec![GlyphId16::new(u16::MAX), gid('E')?]), AlternateSet::new(vec![gid('Y')?])],
    );
    let context = ChainedSequenceContext::from(ChainedSequenceContextFormat3::new(
        vec![],
        vec![CoverageFormat1::new(vec![gid('j')?]).into(), CoverageFormat1::new(vec![gid('k')?]).into()],
        vec![],
        vec![SequenceLookupRecord::new(0, 10)],
    ));
    let rules =
        SequenceRuleSet::new(vec![SequenceRule::new(vec![gid('t')?], vec![SequenceLookupRecord::new(0, 17), SequenceLookupRecord::new(0, 18)])]);
    let rule_set =
        SequenceContext::from(SequenceContextFormat1::new(CoverageFormat1::new(vec![gid('a')?, gid('r')?]).into(), vec![None, Some(rules)]));
    let split = MultipleSubstFormat1::new(CoverageFormat1::new(vec![gid('c')?]).into(), vec![Sequence::new(vec![gid('H')?, gid('K')?])]);
    let superiors = AlternateSubstFormat1::new(CoverageFormat1::new(vec![gid('g')?]).into(), vec![AlternateSet::new(vec![gid('1')?, gid('2')?])]);
    // Lookups 10 and 18 are called by 9 and 17, respectively.
    let lookups = SubstitutionLookupList::new(vec![
        ligature('/', &['m', '5'], 'W')?,
        ligature('W', &['x'], 'V')?,
        ligature('q', &['x'], 'Q')?,
        ligature('z', &['z'], 'T')?,
        ligature('M', &['N'], 'R')?,
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![small])),
        ligature('v', &['v'], 'V')?,
        ligature('B', &['B'], 'C')?,
        SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![swashes])),
        SubstitutionLookup::ChainContextual(Lookup::new(Default::default(), vec![context.into()])),
        ligature('j', &['k'], 'J')?,
        ligature('f', &['f'], 'F')?,
        ligature('F', &['i'], 'G')?,
        ligature('l', &['l'], 'L')?,
        ligature('L', &['i'], 'I')?,
        SubstitutionLookup::Single(Lookup::new(Default::default(), vec![historical])),
        ligature('p', &[' ', 'u'], 'P')?,
        SubstitutionLookup::Contextual(Lookup::new(Default::default(), vec![rule_set.into()])),
        ligature('r', &['t'], 'U')?,
        SubstitutionLookup::Multiple(Lookup::new(Default::default(), vec![split])),
        ligature('K', &['x'], 'Z')?,
        ligature('r', &['s'], 'X')?,
        SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![superiors])),
        ligature('2', &['2'], '3')?,
    ]);
    // Features sorted by tag, as OpenType requires.
    let features: [(&[u8; 4], Vec<u16>); _] = [
        (b"calt", vec![0, 1, 9, 16, 17, 19, 20, 21]),
        (b"dlig", vec![2, 6, 7, 23]),
        (b"hist", vec![15]),
        (b"hlig", vec![3, 4]),
        (b"liga", vec![4, 11, 12, 13, 14]),
        (b"salt", vec![8]),
        (b"smcp", vec![5]),
        (b"sups", vec![22]),
    ];
    let records: Vec<FeatureRecord> =
        features.into_iter().map(|(tag, lookups)| FeatureRecord::new(Tag::new(tag), Feature::new(None, lookups))).collect();
    let indices = (0..records.len() as u16).collect();
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(indices)), vec![]))]);
    builder.add_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`aliased_joining_font`].
pub const ALIASED_JOINING_FAMILY: &str = "Alias Jointest Sans";

/// [`joining_alternates_font`] with Latin `B` and the Arabic initial beh presentation form
/// U+FE91 both mapped to beh's initial glyph. Only the presentation form should insert beh.
pub fn aliased_joining_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    let bytes = joining_alternates_font()?;
    let font = skrifa::FontRef::new(&bytes).ok()?;
    let source = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let initial = write_fonts::types::GlyphId::new(source.charmap().map('B')?.to_u32());
    let mut mappings =
        font.charmap().mappings().filter_map(|(c, g)| Some((char::from_u32(c)?, write_fonts::types::GlyphId::new(g.to_u32())))).collect::<Vec<_>>();
    mappings.extend([('B', initial), ('\u{FE91}', initial)]);
    let cmap = Cmap::from_mappings(mappings).ok()?;
    let name = name_table(&[
        (1, ALIASED_JOINING_FAMILY),
        (2, "Regular"),
        (4, "Alias Jointest Sans Regular"),
        (5, "Version 1.000"),
        (6, "AliasJointestSans-Regular"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(&cmap).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family and private-use character of [`contextual_fallback_font`].
pub const CONTEXTUAL_FALLBACK_FAMILY: &str = "Contextual Fallbacktest Sans";
pub const CONTEXTUAL_FALLBACK_CHAR: char = '\u{F6084}';

/// A fallback fixture with coverage no bundled face shares: `ccmp` draws its private-use
/// character (n) as m, whose `cv01` alternate d has no applicable character-style feature.
pub fn contextual_fallback_font() -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{Gsub, SingleSubst, SingleSubstFormat2, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    let base = remapped_source_sans(
        CONTEXTUAL_FALLBACK_FAMILY,
        "ContextualFallbacktestSans-Regular",
        &[(CONTEXTUAL_FALLBACK_CHAR, 'n'), ('a', 'a'), (' ', ' ')],
    )?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let [n, m, d] = source_sans_gids(['n', 'm', 'd'])?;
    let single = |from, to| {
        SubstitutionLookup::Single(Lookup::new(
            Default::default(),
            vec![SingleSubst::from(SingleSubstFormat2::new(CoverageFormat1::new(vec![GlyphId16::new(from)]).into(), vec![GlyphId16::new(to)]))],
        ))
    };
    let lookups = SubstitutionLookupList::new(vec![single(n, m), single(m, d)]);
    let features = FeatureList::new(vec![
        FeatureRecord::new(Tag::new(b"ccmp"), Feature::new(None, vec![0])),
        FeatureRecord::new(Tag::new(b"cv01"), Feature::new(None, vec![1])),
    ]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0, 1])), vec![]))]);
    let mut builder = FontBuilder::new();
    builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`ligature_caret_font`].
pub const LIGATURE_CARET_FAMILY: &str = "Carettest Sans";

/// The glyph [`ligature_caret_font`]'s `liga` gives for f + i: W, wider than either letter.
pub const LIGATURE_CARET_GLYPH: char = 'W';

/// A test-only cmap over bundled Source Sans 3 for f, i and the space, whose `GSUB` `liga` joins f +
/// i into [`LIGATURE_CARET_GLYPH`]. With `caret`, a `GDEF` ligature caret list puts that glyph's one
/// caret at x = `caret` font units; without it the font has no `GDEF` table. `None` when it can't be
/// built.
pub fn ligature_caret_font(caret: Option<i16>) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;
    use write_fonts::tables::gdef::{CaretValue, Gdef, LigCaretList, LigGlyph};
    use write_fonts::tables::gsub::{Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mapping = [('f', 'f'), ('i', 'i'), (' ', ' ')];
    let mappings = mapping.into_iter().map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = LIGATURE_CARET_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Carettest Sans Regular"), (6, "CarettestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let ligature = gid(LIGATURE_CARET_GLYPH)?;
    let subst = LigatureSubstFormat1::new(
        CoverageFormat1::new(vec![gid('f')?]).into(),
        vec![LigatureSet::new(vec![Ligature::new(ligature, vec![gid('i')?])])],
    );
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"liga"), Feature::new(None, vec![0]))]);
    let lookups = SubstitutionLookupList::new(vec![SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![subst]))]);
    let langsys = || Script::new(Some(LangSys::new(vec![0])), vec![]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), langsys()), ScriptRecord::new(Tag::new(b"latn"), langsys())]);
    builder.add_table(&Gsub::new(scripts, features, lookups)).ok()?;
    if let Some(x) = caret {
        let carets = LigCaretList::new(CoverageFormat1::new(vec![ligature]).into(), vec![LigGlyph::new(vec![CaretValue::format_1(x)])]);
        builder.add_table(&Gdef::new(None, None, Some(carets), None)).ok()?;
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GDEF") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`vertical_ligature_caret_font`].
pub const VERTICAL_LIGATURE_CARET_FAMILY: &str = "Vertical Carettest Sans";

/// [`ligature_caret_font`] with its one caret at y = `caret` font units, as family
/// [`VERTICAL_LIGATURE_CARET_FAMILY`], with vertical metrics (`vhea`, `vmtx` and `VORG`): every glyph
/// one em down the column with its vertical origin at 0.88 em. `None` when it can't be built.
pub fn vertical_ligature_caret_font(caret: i16) -> Option<Vec<u8>> {
    let base = ligature_caret_font(Some(caret))?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let n = font.maxp().ok()?.num_glyphs();
    let be16 = |v: &mut Vec<u8>, x: i16| v.extend_from_slice(&x.to_be_bytes());
    // vmtx: (advance height, top side bearing) for every glyph; VORG gives the origin.
    let mut vmtx = Vec::with_capacity(4 * usize::from(n));
    for _ in 0..n {
        vmtx.extend_from_slice(&1000_u16.to_be_bytes());
        be16(&mut vmtx, 0);
    }
    // vhea 1.1: ascent/descent of the em box across the column, then the metrics' count.
    let mut vhea = Vec::with_capacity(36);
    vhea.extend_from_slice(&0x0001_1000_u32.to_be_bytes());
    for x in [500, -500, 0] {
        be16(&mut vhea, x);
    }
    vhea.extend_from_slice(&1000_u16.to_be_bytes());
    for x in [0, 0, 1000, 1, 0, 0, 0, 0, 0, 0, 0] {
        be16(&mut vhea, x);
    }
    vhea.extend_from_slice(&n.to_be_bytes());
    // VORG 1.0: the default origin and no glyph that differs.
    let mut vorg = Vec::new();
    for x in [1, 0, 880, 0] {
        be16(&mut vorg, x);
    }
    let family = VERTICAL_LIGATURE_CARET_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Vertical Carettest Sans Regular"), (6, "VerticalCarettestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_raw(Tag::new(b"vhea"), vhea);
    builder.add_raw(Tag::new(b"vmtx"), vmtx);
    builder.add_raw(Tag::new(b"VORG"), vorg);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// [`vertical_ligature_caret_font`] with its one caret at y = `caret` font units, f + i joined by
/// `ccmp` (which shaping applies top to bottom too, unlike `liga`), and its `GPOS` replaced by a
/// `vpal` single adjustment that changes the ligature glyph's advance down the column by
/// `y_advance` font units. `None` when it can't be built.
pub fn proportional_vertical_ligature_caret_font(caret: i16, y_advance: i16) -> Option<Vec<u8>> {
    use write_fonts::tables::gpos::{Gpos, PositionLookup, PositionLookupList, SinglePos, ValueRecord};
    use write_fonts::tables::gsub::{Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    let base = vertical_ligature_caret_font(caret)?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let gid = |c| Some(GlyphId16::new(source_sans_gid(c)?));
    let ligature = gid(LIGATURE_CARET_GLYPH)?;
    let langsys = || Script::new(Some(LangSys::new(vec![0])), vec![]);
    let scripts = || ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), langsys()), ScriptRecord::new(Tag::new(b"latn"), langsys())]);
    let subst = LigatureSubstFormat1::new(
        CoverageFormat1::new(vec![gid('f')?]).into(),
        vec![LigatureSet::new(vec![Ligature::new(ligature, vec![gid('i')?])])],
    );
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"ccmp"), Feature::new(None, vec![0]))]);
    let lookups = SubstitutionLookupList::new(vec![SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![subst]))]);
    let gsub = Gsub::new(scripts(), features, lookups);
    let pos = SinglePos::format_1(CoverageFormat1::new(vec![ligature]).into(), ValueRecord::new().with_y_advance(y_advance));
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"vpal"), Feature::new(None, vec![0]))]);
    let lookups = PositionLookupList::new(vec![PositionLookup::Single(Lookup::new(Default::default(), vec![pos]))]);
    let mut builder = FontBuilder::new();
    builder.add_table(&gsub).ok()?;
    builder.add_table(&Gpos::new(scripts(), features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`variable_ligature_caret_font`].
pub const VARIABLE_LIGATURE_CARET_FAMILY: &str = "Varicaret Sans";

/// [`ligature_caret_font`] as a variable font of family [`VARIABLE_LIGATURE_CARET_FAMILY`]: one
/// weight axis (400–700, default 400) with the named instances Regular (400) and Bold (700), and a
/// `GDEF` ligature caret list whose one caret is a format 3 value at x = `caret` font units with a
/// variation index into the `GDEF` item variation store that moves it by `delta` at 700. `None`
/// when it can't be built.
pub fn variable_ligature_caret_font(caret: i16, delta: i16) -> Option<Vec<u8>> {
    use write_fonts::tables::gdef::{CaretValue, Gdef, LigCaretList, LigGlyph};
    use write_fonts::tables::layout::{CoverageFormat1, DeviceOrVariationIndex};
    use write_fonts::tables::variations::{ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList};
    use write_fonts::types::GlyphId16;

    let base = ligature_caret_font(None)?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let ligature = GlyphId16::new(source_sans_gid(LIGATURE_CARET_GLYPH)?);
    let value = CaretValue::format_3(caret, DeviceOrVariationIndex::variation_index(0, 0));
    let carets = LigCaretList::new(CoverageFormat1::new(vec![ligature]).into(), vec![LigGlyph::new(vec![value])]);
    let mut gdef = Gdef::new(None, None, Some(carets), None);
    let region = VariationRegion::new(vec![RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0))]);
    // One delta set of one 16-bit delta for the one region.
    let data = ItemVariationData::new(1, 1, vec![0], delta.to_be_bytes().to_vec());
    gdef.item_var_store = Some(ItemVariationStore::new(VariationRegionList::new(1, vec![region]), vec![Some(data)])).into();
    let axis = VariationAxisRecord {
        axis_tag: Tag::new(b"wght"),
        min_value: Fixed::from_i32(400),
        default_value: Fixed::from_i32(400),
        max_value: Fixed::from_i32(700),
        flags: 0,
        axis_name_id: NameId::new(256),
    };
    let instance = |name: u16, wght: i32| InstanceRecord {
        subfamily_name_id: NameId::new(name),
        flags: 0,
        coordinates: vec![Fixed::from_i32(wght)],
        post_script_name_id: None,
    };
    let fvar = Fvar::new(AxisInstanceArrays::new(vec![axis], vec![instance(257, 400), instance(258, 700)]));
    let family = VARIABLE_LIGATURE_CARET_FAMILY;
    let name = name_table(&[
        (1, family),
        (2, "Regular"),
        (4, "Varicaret Sans Regular"),
        (6, "VaricaretSans-Regular"),
        (256, "Weight"),
        (257, "Regular"),
        (258, "Bold"),
    ])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(&gdef).ok()?.add_table(&fvar).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// [`variable_ligature_caret_font`] whose ligature glyph's advance also changes by `advance_delta`
/// font units at 700: through an `HVAR` table when `hvar`, else through the advance phantom point of
/// a `gvar` table that leaves every outline where it is. `None` when it can't be built.
pub fn varied_advance_ligature_caret_font(caret: i16, delta: i16, advance_delta: i16, hvar: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::hvar::Hvar;
    use write_fonts::tables::variations::{ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList};

    let base = variable_ligature_caret_font(caret, delta)?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let ligature = u32::from(source_sans_gid(LIGATURE_CARET_GLYPH)?);
    let glyphs = u32::from(font.maxp().ok()?.num_glyphs());
    let mut builder = FontBuilder::new();
    if hvar {
        let region = VariationRegion::new(vec![RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0))]);
        // One delta set of one 16-bit delta per glyph, read by glyph id: only the ligature's is not zero.
        let deltas = (0..glyphs).flat_map(|g| if g == ligature { advance_delta } else { 0 }.to_be_bytes()).collect();
        let data = ItemVariationData::new(u16::try_from(glyphs).ok()?, 1, vec![0], deltas);
        let store = ItemVariationStore::new(VariationRegionList::new(1, vec![region]), vec![Some(data)]);
        builder.add_table(&Hvar::new(store, None, None, None)).ok()?;
    } else {
        let (glyf, loca) = (font.glyf().ok()?, font.loca(None).ok()?);
        let mut variations = Vec::new();
        for g in 0..glyphs {
            let deltas = if g == ligature {
                let points = match loca.get_glyf(GlyphId::new(g), &glyf).ok()?? {
                    Glyph::Simple(s) => s.num_points(),
                    Glyph::Composite(c) => c.components().count(),
                };
                let mut d: Vec<GlyphDelta> = (0..points).map(|_| GlyphDelta::required(0, 0)).collect();
                // The phantom points: left side bearing, advance, top, bottom.
                d.extend([(0, 0), (advance_delta, 0), (0, 0), (0, 0)].map(|(x, y)| GlyphDelta::required(x, y)));
                vec![GlyphDeltas::new(vec![Tent::new(F2Dot14::from_f32(1.0), None)], d)]
            } else {
                vec![]
            };
            variations.push(GlyphVariations::new(write_fonts::types::GlyphId::new(g), deltas));
        }
        builder.add_table(&Gvar::new(variations, 1).ok()?).ok()?;
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The glyph whose vertical metrics [`varied_vertical_metrics_font`] varies.
pub const VARIED_VERTICAL_GLYPH: char = 'f';

/// How far up [`VerticalVariations::VvarSideBearingOutline`] moves [`VARIED_VERTICAL_GLYPH`]'s
/// outline at 700, in font units.
pub const VARIED_VERTICAL_OUTLINE_RISE: i16 = 60;

/// Where [`varied_vertical_metrics_font`] keeps its vertical metric variations.
#[derive(Clone, Copy, Debug)]
pub enum VerticalVariations {
    /// `VVAR` advance height and vertical origin deltas, with a `VORG` table.
    VvarOrigin,
    /// `VVAR` advance height and top side bearing deltas, without `VORG`.
    VvarSideBearing,
    /// [`VerticalVariations::VvarSideBearing`] with a `gvar` table that moves the glyph's outline
    /// up by [`VARIED_VERTICAL_OUTLINE_RISE`] font units and leaves its phantom points where they
    /// are; the top side bearing delta is `origin_delta` less that rise.
    VvarSideBearingOutline,
    /// The `gvar` deltas of the top and bottom phantom points, without `VVAR` or `VORG`.
    Gvar,
    /// No metric variations: `gvar` moves the outline of the dot of the composite glyph i up by
    /// `origin_delta` font units, and the component the glyph takes its metrics from has no
    /// variation data, so the glyph's phantom points stay where they are.
    GvarComponent,
}

/// [`variable_ligature_caret_font`] (family [`VARIABLE_LIGATURE_CARET_FAMILY`], weight 400–700) with
/// vertical metrics (`vhea` and `vmtx`): every glyph one em down the column with its vertical origin
/// at 0.88 em at the default weight. At 700, [`VARIED_VERTICAL_GLYPH`]'s advance down the column
/// changes by `advance_delta` font units and its vertical origin by `origin_delta`, through the
/// tables `kind` names; its outline stays where it is, except with
/// [`VerticalVariations::VvarSideBearingOutline`] ([`VerticalVariations::GvarComponent`] moves another
/// glyph's outline instead). `None` when it can't be built.
pub fn varied_vertical_metrics_font(advance_delta: i16, origin_delta: i16, kind: VerticalVariations) -> Option<Vec<u8>> {
    use write_fonts::tables::variations::{
        DeltaSetIndexMap, ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList,
    };
    use write_fonts::tables::vvar::Vvar;

    let base = variable_ligature_caret_font(150, 0)?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let n = font.maxp().ok()?.num_glyphs();
    let target = u32::from(source_sans_gid(VARIED_VERTICAL_GLYPH)?);
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let be16 = |v: &mut Vec<u8>, x: i16| v.extend_from_slice(&x.to_be_bytes());
    // vmtx: (advance height, top side bearing = origin − the glyph's top) for every glyph.
    let mut vmtx = Vec::with_capacity(4 * usize::from(n));
    for g in 0..u32::from(n) {
        let top = metrics.bounds(GlyphId::new(g)).map_or(0.0, |b| b.y_max).round() as i16;
        vmtx.extend_from_slice(&1000_u16.to_be_bytes());
        be16(&mut vmtx, 880 - top);
    }
    // vhea 1.1: ascent/descent of the em box across the column, then the metrics' count.
    let mut vhea = Vec::with_capacity(36);
    vhea.extend_from_slice(&0x0001_1000_u32.to_be_bytes());
    for x in [500, -500, 0] {
        be16(&mut vhea, x);
    }
    vhea.extend_from_slice(&1000_u16.to_be_bytes());
    for x in [0, 0, 1000, 1, 0, 0, 0, 0, 0, 0, 0] {
        be16(&mut vhea, x);
    }
    vhea.extend_from_slice(&n.to_be_bytes());
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"vhea"), vhea);
    builder.add_raw(Tag::new(b"vmtx"), vmtx);
    let outline_rise = if matches!(kind, VerticalVariations::VvarSideBearingOutline) { VARIED_VERTICAL_OUTLINE_RISE } else { 0 };
    if matches!(kind, VerticalVariations::VvarOrigin | VerticalVariations::VvarSideBearing | VerticalVariations::VvarSideBearingOutline) {
        let region = VariationRegion::new(vec![RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0))]);
        // Three delta sets of one 16-bit delta: none, the advance's and the origin's (or the top
        // side bearing's, which with the outline's rise moves the origin by `origin_delta`).
        let deltas = [0, advance_delta, origin_delta.checked_sub(outline_rise)?].into_iter().flat_map(i16::to_be_bytes).collect();
        let data = ItemVariationData::new(3, 1, vec![0], deltas);
        let store = ItemVariationStore::new(VariationRegionList::new(1, vec![region]), vec![Some(data)]);
        let map = |set: u32| (0..u32::from(n)).map(|g| if g == target { set } else { 0 }).collect::<DeltaSetIndexMap>();
        let vvar = if matches!(kind, VerticalVariations::VvarOrigin) {
            // VORG 1.0: the default origin and no glyph that differs.
            let mut vorg = Vec::new();
            for x in [1, 0, 880, 0] {
                be16(&mut vorg, x);
            }
            builder.add_raw(Tag::new(b"VORG"), vorg);
            Vvar::new(store, Some(map(1)), None, None, Some(map(2)))
        } else {
            Vvar::new(store, Some(map(1)), Some(map(2)), None, None)
        };
        builder.add_table(&vvar).ok()?;
    }
    if matches!(kind, VerticalVariations::Gvar | VerticalVariations::GvarComponent | VerticalVariations::VvarSideBearingOutline) {
        let (glyf, loca) = (font.glyf().ok()?, font.loca(None).ok()?);
        let component = matches!(kind, VerticalVariations::GvarComponent);
        // The glyph that varies: the target, or the last component (the dot) of i.
        let varied = if component {
            let Glyph::Composite(i) = loca.get_glyf(GlyphId::new(u32::from(source_sans_gid('i')?)), &glyf).ok()?? else { return None };
            u32::from(i.components().last()?.glyph.to_u16())
        } else {
            target
        };
        let mut variations = Vec::new();
        for g in 0..u32::from(n) {
            let deltas = if g == varied {
                let points = match loca.get_glyf(GlyphId::new(g), &glyf).ok()?? {
                    Glyph::Simple(s) => s.num_points(),
                    Glyph::Composite(c) => c.components().count(),
                };
                let (outline, phantom) = match kind {
                    VerticalVariations::GvarComponent => (origin_delta, [(0, 0), (0, 0), (0, 0), (0, 0)]),
                    VerticalVariations::VvarSideBearingOutline => (outline_rise, [(0, 0), (0, 0), (0, 0), (0, 0)]),
                    // Left side bearing, advance, top (the vertical origin), bottom.
                    _ => (0, [(0, 0), (0, 0), (0, origin_delta), (0, origin_delta - advance_delta)]),
                };
                let mut d: Vec<GlyphDelta> = (0..points).map(|_| GlyphDelta::required(0, outline)).collect();
                d.extend(phantom.map(|(x, y)| GlyphDelta::required(x, y)));
                vec![GlyphDeltas::new(vec![Tent::new(F2Dot14::from_f32(1.0), None)], d)]
            } else {
                vec![]
            };
            variations.push(GlyphVariations::new(write_fonts::types::GlyphId::new(g), deltas));
        }
        builder.add_table(&Gvar::new(variations, 1).ok()?).ok()?;
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// [`varied_vertical_metrics_font`] (family [`VARIABLE_LIGATURE_CARET_FAMILY`], weight 400–700, the
/// same `vhea` and `vmtx`) with `CFF2` outlines in place of `glyf`: [`VARIED_VERTICAL_GLYPH`] is a
/// rectangle whose top, where its top side bearing puts its vertical origin at 0.88 em, a `blend`
/// moves up by `top_delta` font units at 700, and every other glyph has no outline. With
/// `vvar_advance`, a `VVAR` table changes the glyph's advance down the column by `advance_delta` at
/// 700 and holds no top side bearing deltas. The font has no `VORG` and no `gvar`. `None` when it
/// can't be built.
pub fn cff2_vertical_metrics_font(advance_delta: i16, top_delta: i16, vvar_advance: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::variations::{
        DeltaSetIndexMap, ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList,
    };
    use write_fonts::tables::vvar::Vvar;

    let base = varied_vertical_metrics_font(0, 0, VerticalVariations::Gvar)?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let n = font.maxp().ok()?.num_glyphs();
    let target = source_sans_gid(VARIED_VERTICAL_GLYPH)?;
    let top = 880_i16.checked_sub(font.vmtx().ok()?.side_bearing(GlyphId::new(u32::from(target)))?)?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"CFF2"), cff2_rectangle_table(n, target, top, top_delta)?);
    if vvar_advance {
        let region = VariationRegion::new(vec![RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0))]);
        // Two delta sets of one 16-bit delta: none and the advance's.
        let deltas = [0, advance_delta].into_iter().flat_map(i16::to_be_bytes).collect();
        let store = ItemVariationStore::new(VariationRegionList::new(1, vec![region]), vec![Some(ItemVariationData::new(2, 1, vec![0], deltas))]);
        let map = (0..n).map(|g| u32::from(g == target)).collect::<DeltaSetIndexMap>();
        builder.add_table(&Vvar::new(store, Some(map), None, None, None)).ok()?;
    }
    let outlines = [Tag::new(b"glyf"), Tag::new(b"loca"), Tag::new(b"gvar")];
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) && !outlines.contains(&tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// A `CFF2` table of `glyphs` charstrings, all empty but `target`'s: a rectangle from (100, 0) to
/// (500, `top`) whose top moves by `top_delta` font units at the axis maximum, through a `blend`
/// with the one region (0 to 1, peak 1) of the table's item variation store. `None` when it can't
/// be built.
fn cff2_rectangle_table(glyphs: u16, target: u16, top: i16, top_delta: i16) -> Option<Vec<u8>> {
    use write_fonts::tables::variations::{ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList};

    // Charstring numbers as 16-bit integers (28), then the operator.
    let op = |s: &mut Vec<u8>, args: &[i16], operator: &[u8]| {
        for a in args {
            s.push(28);
            s.extend_from_slice(&a.to_be_bytes());
        }
        s.extend_from_slice(operator);
    };
    let mut rectangle = Vec::new();
    op(&mut rectangle, &[100, 0], &[21]); // rmoveto
    op(&mut rectangle, &[400], &[6]); // hlineto
    op(&mut rectangle, &[top, top_delta, 1], &[16, 7]); // blend, vlineto
    op(&mut rectangle, &[-400], &[6]); // hlineto, the outline closing back down the left side
    // A CFF2 INDEX: a 32-bit count, then 4-byte offsets from 1 and the data.
    let index = |items: &[&[u8]]| -> Option<Vec<u8>> {
        let mut v = u32::try_from(items.len()).ok()?.to_be_bytes().to_vec();
        if items.is_empty() {
            return Some(v);
        }
        v.push(4);
        let mut offset = 1_u32;
        v.extend_from_slice(&offset.to_be_bytes());
        for item in items {
            offset += u32::try_from(item.len()).ok()?;
            v.extend_from_slice(&offset.to_be_bytes());
        }
        items.iter().for_each(|item| v.extend_from_slice(item));
        Some(v)
    };
    // DICT operands as 32-bit integers (29), so that offsets do not change the DICT's length.
    let dict = |d: &mut Vec<u8>, args: &[usize], operator: &[u8]| -> Option<()> {
        for a in args {
            d.push(29);
            d.extend_from_slice(&i32::try_from(*a).ok()?.to_be_bytes());
        }
        d.extend_from_slice(operator);
        Some(())
    };
    let charstrings: Vec<&[u8]> = (0..glyphs).map(|g| if g == target { &rectangle[..] } else { &[][..] }).collect();
    let charstrings = index(&charstrings)?;
    let region = VariationRegion::new(vec![RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0))]);
    let store = ItemVariationStore::new(VariationRegionList::new(1, vec![region]), vec![Some(ItemVariationData::new(0, 0, vec![0], vec![]))]);
    let store = write_fonts::dump_table(&store).ok()?;
    let mut vstore = u16::try_from(store.len()).ok()?.to_be_bytes().to_vec();
    vstore.extend_from_slice(&store);
    let private = [139, 22]; // 0 vsindex
    // The header (5 bytes), the top DICT (three operands of 5 bytes and four operator bytes) and the
    // empty global subroutine INDEX (4 bytes), then the charstrings, the variation store, the font
    // DICT INDEX and the private DICT.
    let top_dict_length = 19;
    let charstrings_at = 5 + top_dict_length + 4;
    let vstore_at = charstrings_at + charstrings.len();
    let fd_array_at = vstore_at + vstore.len();
    let mut font_dict = Vec::new();
    dict(&mut font_dict, &[private.len(), 0], &[18])?;
    let private_at = fd_array_at + index(&[&font_dict])?.len();
    font_dict.clear();
    dict(&mut font_dict, &[private.len(), private_at], &[18])?;
    let mut top_dict = Vec::new();
    dict(&mut top_dict, &[charstrings_at], &[17])?;
    dict(&mut top_dict, &[fd_array_at], &[12, 36])?;
    dict(&mut top_dict, &[vstore_at], &[24])?;
    if top_dict.len() != top_dict_length {
        return None;
    }
    let mut table = vec![2, 0, 5];
    table.extend_from_slice(&u16::try_from(top_dict_length).ok()?.to_be_bytes());
    table.extend_from_slice(&top_dict);
    table.extend_from_slice(&index(&[])?);
    table.extend_from_slice(&charstrings);
    table.extend_from_slice(&vstore);
    table.extend_from_slice(&index(&[&font_dict])?);
    table.extend_from_slice(&private);
    Some(table)
}

/// [`ligature_caret_font`] with its one caret at x = `caret` font units and a `GPOS` `kern` single
/// adjustment that places the ligature glyph `x` font units right of its pen position. `None` when
/// it can't be built.
pub fn placed_ligature_caret_font(caret: i16, x: i16) -> Option<Vec<u8>> {
    use write_fonts::tables::gpos::{Gpos, PositionLookup, PositionLookupList, SinglePos, ValueRecord};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    let base = ligature_caret_font(Some(caret))?;
    let font = skrifa::FontRef::new(&base).ok()?;
    let ligature = GlyphId16::new(source_sans_gid(LIGATURE_CARET_GLYPH)?);
    let pos = SinglePos::format_1(CoverageFormat1::new(vec![ligature]).into(), ValueRecord::new().with_x_placement(x));
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"kern"), Feature::new(None, vec![0]))]);
    let lookups = PositionLookupList::new(vec![PositionLookup::Single(Lookup::new(Default::default(), vec![pos]))]);
    let langsys = || Script::new(Some(LangSys::new(vec![0])), vec![]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), langsys()), ScriptRecord::new(Tag::new(b"latn"), langsys())]);
    let mut builder = FontBuilder::new();
    builder.add_table(&Gpos::new(scripts, features, lookups)).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`pair_kerning_font`].
pub const PAIR_KERNING_FAMILY: &str = "Pairtest Sans";

/// The family of [`no_pair_kerning_font`].
pub const NO_PAIR_KERNING_FAMILY: &str = "No Pairtest Sans";

/// A font with the bundled Source Sans 3 outlines and no `GPOS` or `kern` table.
pub fn no_pair_kerning_font() -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let family = NO_PAIR_KERNING_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "No Pairtest Sans Regular"), (6, "NoPairtestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !matches!(tag, t if t == Tag::new(b"name") || t == Tag::new(b"GPOS") || t == Tag::new(b"kern")) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`right_to_left_optical_font`].
pub const RIGHT_TO_LEFT_OPTICAL_FAMILY: &str = "Right-to-left Profile Sans";

/// Two Hebrew characters mapped to the bundled Source Sans 3 A and V outlines.
pub fn right_to_left_optical_font() -> Option<Vec<u8>> {
    remapped_source_sans(RIGHT_TO_LEFT_OPTICAL_FAMILY, "RtlProfileSans-Regular", &[('א', 'A'), ('ב', 'V')])
}

/// The family of [`ideograph_optical_font`].
pub const IDEOGRAPH_OPTICAL_FAMILY: &str = "Ideograph Profile Sans";

/// Two ideographs, two kana and a fullwidth letter mapped to the bundled Source Sans 3 A, V, T, o
/// and W outlines: shapes Optical would space, on characters that keep the font's spacing.
pub fn ideograph_optical_font() -> Option<Vec<u8>> {
    remapped_source_sans(IDEOGRAPH_OPTICAL_FAMILY, "IdeographProfileSans-Regular", &[('日', 'A'), ('本', 'V'), ('カ', 'T'), ('な', 'o'), ('Ｗ', 'W')])
}

/// The family of [`two_script_font`], a Japanese name.
pub const TWO_SCRIPT_FAMILY: &str = "見本ゴシック";

/// A face made for Japanese, as its name tells, that maps the Latin A to the bundled Source Sans 3
/// `A` outline, and the ideograph 日 and the kana カ to its `V` and `T` outlines.
pub fn two_script_font() -> Option<Vec<u8>> {
    remapped_source_sans(TWO_SCRIPT_FAMILY, "MihonGothic-Regular", &[('A', 'A'), ('カ', 'T'), ('日', 'V')])
}

/// The family of [`inked_space_font`].
pub const INKED_SPACE_FAMILY: &str = "Inkedspacetest Sans";

/// A face that draws its space: it maps the space to the bundled Source Sans 3 `-` outline, and § to its own.
pub fn inked_space_font() -> Option<Vec<u8>> {
    remapped_source_sans(INKED_SPACE_FAMILY, "InkedspacetestSans-Regular", &[(' ', '-'), ('§', '§')])
}

/// A face named `family` that maps only the characters of `mapping` to the bundled Source Sans 3
/// outlines of their letters, with no `GPOS` or `kern` table.
pub(crate) fn remapped_source_sans(family: &str, postscript: &str, mapping: &[(char, char)]) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mappings = mapping.iter().map(|&(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let full = format!("{family} Regular");
    let name = name_table(&[(1, family), (2, "Regular"), (4, full.as_str()), (6, postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GPOS") && tag != Tag::new(b"kern") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`private_use_font`].
pub const PRIVATE_USE_FAMILY: &str = "Private Use Sans";

/// The character [`private_use_font`] maps: the first code point of Supplementary Private Use
/// Area-A, which no bundled or craft-fonts face covers.
pub const PRIVATE_USE_CHAR: char = '\u{F0000}';

/// A face that maps only [`PRIVATE_USE_CHAR`] to the bundled Source Sans 3 `H` outline, for tests
/// that need a character no other font covers, with or without craft-fonts.
pub fn private_use_font() -> Option<Vec<u8>> {
    remapped_source_sans(PRIVATE_USE_FAMILY, "PrivateUseSans-Regular", &[(PRIVATE_USE_CHAR, 'H')])
}

/// The family of [`spacing_comma_font`].
pub const SPACING_COMMA_FAMILY: &str = "Spacingcomma Sans";

/// A face that maps only U+02BB (a modifier letter) to the bundled Source Sans 3 outline of U+0326
/// (a combining mark), for tests of a shape that is a mark in one face and a character in another.
pub fn spacing_comma_font() -> Option<Vec<u8>> {
    remapped_source_sans(SPACING_COMMA_FAMILY, "SpacingcommaSans-Regular", &[('\u{2BB}', '\u{326}')])
}

/// The bundled Source Sans 3 Regular as the Regular of `family` with PostScript name `postscript`,
/// with glyphs for the characters of `characters` only, for tests of type with a character its font
/// lacks. `None` when it can't be built.
pub fn limited_font(family: &str, postscript: &str, characters: &str) -> Option<Vec<u8>> {
    let mappings: Vec<(char, char)> = characters.chars().map(|c| (c, c)).collect();
    remapped_source_sans(family, postscript, &mappings)
}

/// A Source Sans 3 face that maps each character of `characters`, and no other, to the hyphen's glyph.
pub fn one_glyph_font(family: &str, postscript: &str, characters: &str) -> Option<Vec<u8>> {
    let mappings: Vec<_> = characters.chars().map(|c| (c, '-')).collect();
    remapped_source_sans(family, postscript, &mappings)
}

/// A limited Source Sans 3 face that also maps U+00AD to the space glyph.
pub fn blank_soft_hyphen_font(family: &str, postscript: &str, characters: &str) -> Option<Vec<u8>> {
    let mappings: Vec<_> = characters.chars().map(|c| (c, c)).chain([('\u{00AD}', ' ')]).collect();
    remapped_source_sans(family, postscript, &mappings)
}

/// A limited face whose hyphen maps to a blank space glyph.
pub fn blank_hyphen_font(family: &str, postscript: &str) -> Option<Vec<u8>> {
    remapped_source_sans(family, postscript, &[('-', ' ')])
}

/// A face whose hyphen maps to a blank glyph with zero advance.
pub fn empty_hyphen_font(family: &str, postscript: &str) -> Option<Vec<u8>> {
    without_advance(blank_hyphen_font(family, postscript)?, '-')
}

/// The font `data` with an advance of zero for the glyph it maps `ch` to.
pub fn without_advance(mut data: Vec<u8>, ch: char) -> Option<Vec<u8>> {
    let font = skrifa::FontRef::new(&data).ok()?;
    let gid = font.charmap().map(ch)?.to_u32() as usize;
    let metric = gid.min(usize::from(font.hhea().ok()?.number_of_h_metrics()).checked_sub(1)?);
    let table = font.table_directory.table_records().iter().find(|r| r.tag() == skrifa::Tag::new(b"hmtx"))?.offset() as usize;
    data.get_mut(table + metric * 4..table + metric * 4 + 2)?.copy_from_slice(&0u16.to_be_bytes());
    Some(data)
}

/// The family of [`large_cmap_font`].
pub const LARGE_CMAP_FAMILY: &str = "Largecmap Sans";

/// The family of [`cmapless_font`].
pub const CMAPLESS_FAMILY: &str = "Cmapless Sans";

/// The bundled Source Sans 3 Regular with a `cmap` of `count` characters from U+20000 up, about as
/// many as a large CJK font maps when `count` is 50,000. Each character maps to the font's next
/// glyph in turn after `.notdef`, so most glyphs have several characters.
pub fn large_cmap_font(count: u32) -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let glyphs = u32::from(font.maxp().ok()?.num_glyphs()).checked_sub(1).filter(|n| *n > 0)?;
    let mappings = (0..count).map(|i| Some((char::from_u32(0x2_0000_u32.checked_add(i)?)?, write_fonts::types::GlyphId::new(1 + i % glyphs))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    source_sans_with_cmap(LARGE_CMAP_FAMILY, "LargecmapSans-Regular", Some(write_fonts::dump_table(&cmap).ok()?))
}

/// The bundled Source Sans 3 Regular without a `cmap` table: it maps no character.
pub fn cmapless_font() -> Option<Vec<u8>> {
    source_sans_with_cmap(CMAPLESS_FAMILY, "CmaplessSans-Regular", None)
}

/// The character tables of a [`mac_font`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacTables {
    /// A Mac Roman table in format 0, which has no room for glyph ids past 255: the letters `A` to
    /// `Z` and `a` to `z` only.
    RomanFormat0,
    /// A Mac Roman table in format 6: the letters, the space, `é` and `ﬁ`.
    RomanFormat6,
    /// The table of [`Self::RomanFormat6`] with `A`'s glyph for every code, beside a Windows Unicode
    /// table with the characters' own glyphs.
    RomanAndUnicode,
    /// The table of [`Self::RomanFormat6`] marked as Mac Japanese.
    Japanese,
}

/// The family of [`mac_font`].
pub fn mac_family(tables: MacTables) -> &'static str {
    match tables {
        MacTables::RomanFormat0 => "Macroman Zero Sans",
        MacTables::RomanFormat6 => "Macroman Six Sans",
        MacTables::RomanAndUnicode => "Macroman Unicode Sans",
        MacTables::Japanese => "Macjapanese Sans",
    }
}

/// The bundled Source Sans 3 Regular as family [`mac_family`] with the character tables `tables`,
/// as older Mac fonts have them.
pub fn mac_font(tables: MacTables) -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let charmap = skrifa::FontRef::new(BASE).ok()?.charmap();
    let gid = |c: char| u16::try_from(charmap.map(c)?.to_u32()).ok();
    let mut chars: Vec<(u8, char)> = (b'A'..=b'Z').chain(b'a'..=b'z').map(|code| (code, char::from(code))).collect();
    if tables != MacTables::RomanFormat0 {
        // Their codes in Mac Roman.
        chars.extend([(0x20, ' '), (0x8E, 'é'), (0xDE, 'ﬁ')]);
    }
    let mut glyphs = [0_u16; 256];
    let mut unicode = Vec::new();
    for (code, c) in chars {
        *glyphs.get_mut(usize::from(code))? = gid(if tables == MacTables::RomanAndUnicode { 'A' } else { c })?;
        unicode.push((u32::from(c), gid(c)?));
    }
    unicode.sort_unstable();
    let words = |words: &[u16]| words.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    let mac = if tables == MacTables::RomanFormat0 {
        // Format, length and language.
        let mut table = words(&[0, 262, 0]);
        table.extend(glyphs.iter().map(|g| u8::try_from(*g).ok()).collect::<Option<Vec<u8>>>()?);
        table
    } else {
        // Format, length, language, first code and count.
        let mut table = words(&[6, 10 + 2 * 256, 0, 0, 256]);
        table.extend(words(&glyphs));
        table
    };
    // Version and count, then each table's platform, encoding and offset.
    let encoding = u16::from(tables == MacTables::Japanese);
    let cmap = if tables == MacTables::RomanAndUnicode {
        // The header and the one record of the Windows table's own `cmap` are 12 bytes.
        let windows = crate::sfnt::cmap(&unicode)?.split_off(12);
        let after_mac = u16::try_from(20 + mac.len()).ok()?;
        [words(&[0, 2, 1, encoding, 0, 20, 3, 1, 0, after_mac]), mac, windows].concat()
    } else {
        [words(&[0, 1, 1, encoding, 0, 12]), mac].concat()
    };
    let family = mac_family(tables);
    source_sans_with_cmap(family, &format!("{}-Regular", family.replace(' ', "")), Some(cmap))
}

/// The font `data` with the embedding permissions `fs_type` in its `OS/2` table.
pub fn with_fs_type(mut data: Vec<u8>, fs_type: u16) -> Option<Vec<u8>> {
    let font = skrifa::FontRef::new(&data).ok()?;
    let os2 = font.table_directory.table_records().iter().find(|r| r.tag() == skrifa::Tag::new(b"OS/2"))?.offset() as usize;
    data.get_mut(os2 + 8..os2 + 10)?.copy_from_slice(&fs_type.to_be_bytes());
    Some(data)
}

/// The font `font` with the bytes of `changes` as those tables, or without them (`None`).
pub fn with_tables(font: &[u8], changes: &[(&[u8; 4], Option<Vec<u8>>)]) -> Option<Vec<u8>> {
    let font = skrifa::FontRef::new(font).ok()?;
    let mut builder = FontBuilder::new();
    for (tag, data) in changes {
        if let Some(data) = data {
            builder.add_raw(Tag::new(tag), data.as_slice());
        }
    }
    for r in font.table_directory.table_records() {
        let tag = r.tag().to_be_bytes();
        if changes.iter().all(|(changed, _)| **changed != tag) {
            builder.add_raw(Tag::new(&tag), font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// A lookup of [`with_features`]. Each letter stands for the glyph that draws it in [`SOURCE_SANS`].
#[derive(Clone, Copy, Debug)]
pub enum Substitution<'a> {
    /// The first letter of each pair becomes the second one.
    Single(&'a [(char, char)]),
    /// The letter becomes one of these glyphs, by their ids.
    Alternates(char, &'a [u16]),
    /// These letters in a row become one.
    Ligature(&'a str, char),
    /// After the first letter, the lookup at this index replaces these letters in a row.
    After(char, &'a str, u16),
    /// This lookup with its subtable this many times. It can't be another one of these.
    Copies(usize, &'a Substitution<'a>),
}

/// `font`, [`SOURCE_SANS`] or a test font made from it, under `names`, with a `GSUB` table of these `lookups`.
/// Each of `features`, in the order of their tags, has the lookups at its indices. The scripts are `DFLT`,
/// `dev2` and `latn`. `None` when it can't be built.
pub fn with_features(font: &[u8], names: CopyNames<'_>, features: &[(&[u8; 4], &[u16])], lookups: &[Substitution<'_>]) -> Option<Vec<u8>> {
    use write_fonts::tables::gsub::{
        AlternateSet, AlternateSubstFormat1, Gsub, Ligature, LigatureSet, LigatureSubstFormat1, SingleSubst, SingleSubstFormat2, SubstitutionLookup,
        SubstitutionLookupList,
    };
    use write_fonts::tables::layout::{
        ChainedSequenceContext, ChainedSequenceContextFormat3, CoverageFormat1, CoverageTable, Feature, FeatureList, FeatureRecord, LangSys, Lookup,
        Script, ScriptList, ScriptRecord, SequenceLookupRecord,
    };
    use write_fonts::types::GlyphId16;

    let gid = |c: char| source_sans_gid(c).map(GlyphId16::new);
    let gids = |letters: &str| letters.chars().map(gid).collect::<Option<Vec<_>>>();
    let cover = |glyph: GlyphId16| CoverageTable::from(CoverageFormat1::new(vec![glyph]));
    let lookup = |substitution: &Substitution<'_>| {
        let (substitution, copies) = match *substitution {
            Substitution::Copies(copies, substitution) => (*substitution, copies),
            substitution => (substitution, 1),
        };
        Some(match substitution {
            Substitution::Copies(..) => return None,
            Substitution::Single(pairs) => {
                let mut pairs = pairs.iter().map(|&(from, to)| Some((gid(from)?, gid(to)?))).collect::<Option<Vec<_>>>()?;
                pairs.sort_unstable();
                let (from, to) = pairs.into_iter().unzip();
                let table = SingleSubst::from(SingleSubstFormat2::new(CoverageFormat1::new(from).into(), to));
                SubstitutionLookup::Single(Lookup::new(Default::default(), vec![table; copies]))
            }
            Substitution::Alternates(letter, glyphs) => {
                let set = AlternateSet::new(glyphs.iter().map(|&glyph| GlyphId16::new(glyph)).collect());
                let table = AlternateSubstFormat1::new(cover(gid(letter)?), vec![set]);
                SubstitutionLookup::Alternate(Lookup::new(Default::default(), vec![table; copies]))
            }
            Substitution::Ligature(letters, to) => {
                let mut rest = gids(letters)?;
                let first = rest.remove(0);
                let set = LigatureSet::new(vec![Ligature::new(gid(to)?, rest)]);
                let table = LigatureSubstFormat1::new(cover(first), vec![set]);
                SubstitutionLookup::Ligature(Lookup::new(Default::default(), vec![table; copies]))
            }
            Substitution::After(before, letters, nested) => {
                let input = gids(letters)?.into_iter().map(cover).collect();
                let record = SequenceLookupRecord::new(0, nested);
                let table = ChainedSequenceContextFormat3::new(vec![cover(gid(before)?)], input, vec![], vec![record]);
                SubstitutionLookup::ChainContextual(Lookup::new(Default::default(), vec![ChainedSequenceContext::from(table).into(); copies]))
            }
        })
    };
    let lookups = SubstitutionLookupList::new(lookups.iter().map(lookup).collect::<Option<Vec<_>>>()?);
    let records = features.iter().map(|(tag, lookups)| FeatureRecord::new(Tag::new(tag), Feature::new(None, lookups.to_vec())));
    let records: Vec<FeatureRecord> = records.collect();
    let indices: Vec<u16> = (0..u16::try_from(records.len()).ok()?).collect();
    let script = |tag| ScriptRecord::new(Tag::new(tag), Script::new(Some(LangSys::new(indices.clone())), vec![]));
    let scripts = ScriptList::new(Vec::from([b"DFLT", b"dev2", b"latn"].map(script)));
    let gsub = write_fonts::dump_table(&Gsub::new(scripts, FeatureList::new(records), lookups)).ok()?;
    let (family, style, version, postscript) = names;
    let full = format!("{family} {style}");
    let name = name_table(&[(1, family), (2, style), (4, &full), (5, version), (6, postscript)])?;
    with_tables(font, &[(b"GSUB", Some(gsub)), (b"name", Some(name))])
}

/// The bundled Source Sans 3 Regular named `family`, with `cmap` in place of its own (none when
/// `cmap` is `None`), and its other tables kept.
fn source_sans_with_cmap(family: &str, postscript: &str, cmap: Option<Vec<u8>>) -> Option<Vec<u8>> {
    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let full = format!("{family} Regular");
    let name = name_table(&[(1, family), (2, "Regular"), (4, full.as_str()), (6, postscript)])?;
    let mut builder = FontBuilder::new();
    if let Some(cmap) = cmap {
        builder.add_raw(Tag::new(b"cmap"), cmap);
    }
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"cmap") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of the font [`wedge_type`] is set in.
const WEDGE_FAMILY: &str = "Miter Wedge Sans";

/// Point type at `origin` that shows one glyph 100 pt in size, a wedge that points right, with its
/// layout bounds kept: the glyph starts at `origin`, and its tip, 70 pt right of it and 10 pt above
/// the baseline, ends its advance. A mitered stroke of weight `w` in `style` paints a spike 3.5 `w`
/// long past the tip. The font, which maps only V, goes into [`crate::FontDb::global`]. `None` when
/// it can't be built.
pub fn wedge_type(origin: craft_geom::Point, style: vectorcraft_doc::CharStyle) -> Option<vectorcraft_doc::TextObject> {
    static ADDED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let added = *ADDED.get_or_init(|| {
        let mut outline = kurbo::BezPath::new();
        outline.move_to((0.0, 0.0));
        outline.line_to((700.0, 100.0));
        outline.line_to((0.0, 200.0));
        outline.close_path();
        let info = crate::FileFontInfo {
            family: WEDGE_FAMILY.into(),
            style: "Regular".into(),
            postscript: "MiterWedgeSans-Regular".into(),
            ascent: 800.0,
            descent: -200.0,
            ..Default::default()
        };
        let font = crate::build_file_font(&info, &[crate::FileGlyph { ch: 'V', outline, advance: 700.0 }]);
        font.is_some_and(|f| crate::FontDb::global().add_font(f) > 0)
    });
    let style = vectorcraft_doc::CharStyle { font_family: WEDGE_FAMILY.into(), size: 100.0, ..style };
    let mut t = vectorcraft_doc::TextObject::point(origin, "V", style);
    t.cached_bounds = Some(crate::layout(crate::FontDb::global(), &t).bounds);
    added.then_some(t)
}

/// The family of the font [`overlap_type`] is set in.
const OVERLAP_FAMILY: &str = "Overlap Contour Sans";

/// The family of the second font of [`crossed_type`].
const CROSSING_FAMILY: &str = "Crossing Contour Sans";

/// The `x` of [`overlap_type`] and [`crossed_type`]: a bar over the letter before it, whose contour
/// runs against those of the other characters.
fn crossing_bar() -> kurbo::BezPath {
    use kurbo::Shape;

    kurbo::Rect::new(-560.0, 200.0, -360.0, 500.0).to_path(0.1).reverse_subpaths()
}

/// Add a font of `family` with `glyphs` (character, outline and advance) to
/// [`crate::FontDb::global`]. False when it can't be built.
fn add_contour_font<const N: usize>(family: &str, glyphs: [(char, kurbo::BezPath, f64); N]) -> bool {
    let info = crate::FileFontInfo {
        family: family.into(),
        style: "Regular".into(),
        postscript: format!("{}-Regular", family.replace(' ', "")),
        ascent: 800.0,
        descent: -200.0,
        ..Default::default()
    };
    let glyphs = glyphs.map(|(ch, outline, advance)| crate::FileGlyph { ch, outline, advance });
    crate::build_file_font(&info, &glyphs).is_some_and(|f| crate::FontDb::global().add_font(f) > 0)
}

/// Point type at `origin` that shows `text` in `style`, in a font of five characters drawn with
/// rectangles, its layout bounds kept. In units of 1/1000 em, the crossbar of `H` (170 to 530
/// across, 280 to 420 up) ends inside its two stems (80 to 210 and 490 to 620 across, 0 to 700
/// up). `O` has a counter, and the stem and the dot of `i` are apart. `j` is a stem crossed by a bar
/// under a contour of one point (145 across, 700 up). `x` is a bar (140 to 340 across an `H` before
/// it, 200 to 500 up) that runs against the others. The font goes into [`crate::FontDb::global`].
/// `None` when it can't be built.
pub fn overlap_type(origin: craft_geom::Point, text: &str, style: vectorcraft_doc::CharStyle) -> Option<vectorcraft_doc::TextObject> {
    use kurbo::{Rect, Shape};

    static ADDED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let added = *ADDED.get_or_init(|| {
        let bars = |rects: &[Rect]| rects.iter().flat_map(|r| r.to_path(0.1)).collect::<kurbo::BezPath>();
        let h = bars(&[Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(490.0, 0.0, 620.0, 700.0), Rect::new(170.0, 280.0, 530.0, 420.0)]);
        let mut o = bars(&[Rect::new(80.0, 0.0, 620.0, 700.0)]);
        o.extend(bars(&[Rect::new(210.0, 130.0, 490.0, 570.0)]).reverse_subpaths());
        let i = bars(&[Rect::new(80.0, 0.0, 210.0, 500.0), Rect::new(80.0, 570.0, 210.0, 700.0)]);
        let mut j = bars(&[Rect::new(80.0, 0.0, 210.0, 500.0), Rect::new(40.0, 340.0, 250.0, 420.0)]);
        // The font builder keeps a contour with a segment, and the font stores this one as one point.
        j.move_to((145.0, 700.0));
        j.line_to((145.0, 700.0));
        j.close_path();
        add_contour_font(OVERLAP_FAMILY, [('H', h, 700.0), ('O', o, 700.0), ('i', i, 290.0), ('j', j, 290.0), ('x', crossing_bar(), 700.0)])
    });
    let style = vectorcraft_doc::CharStyle { font_family: OVERLAP_FAMILY.into(), ..style };
    let mut t = vectorcraft_doc::TextObject::point(origin, text, style);
    t.cached_bounds = Some(crate::layout(crate::FontDb::global(), &t).bounds);
    added.then_some(t)
}

/// [`overlap_type`] of an `H` and the `x` that crosses its left stem and its crossbar: one run in
/// one font, or with `two_fonts` two runs, the second in a font whose contours run against those of
/// the first. `None` when a font can't be built.
pub fn crossed_type(origin: craft_geom::Point, two_fonts: bool, style: vectorcraft_doc::CharStyle) -> Option<vectorcraft_doc::TextObject> {
    if !two_fonts {
        return overlap_type(origin, "Hx", style);
    }
    static ADDED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let added = *ADDED.get_or_init(|| add_contour_font(CROSSING_FAMILY, [('x', crossing_bar(), 700.0)]));
    let mut t = overlap_type(origin, "H", style.clone())?;
    t.runs.push(vectorcraft_doc::TextRun::new("x", vectorcraft_doc::CharStyle { font_family: CROSSING_FAMILY.into(), ..style }));
    t.cached_bounds = Some(crate::layout(crate::FontDb::global(), &t).bounds);
    added.then_some(t)
}

/// The family of [`tall_ideograph_font`].
pub const TALL_IDEOGRAPH_FAMILY: &str = "Tall Ideograph Sans";

/// A face that maps the ideograph 编 to the bundled Source Sans 3 `H` outline, which stands on the
/// baseline, with a taller ascent (1,058 units per 1,000) and descent (262) than Source Sans 3 in
/// its `hhea` and `OS/2` tables and no line gap: the vertical proportions of a CJK system face.
pub fn tall_ideograph_font() -> Option<Vec<u8>> {
    const ASCENT: i16 = 1058;
    const DESCENT: i16 = 262;
    let mut data = remapped_source_sans(TALL_IDEOGRAPH_FAMILY, "TallIdeographSans-Regular", &[('编', 'H')])?;
    let tables: Vec<(Tag, usize)> = {
        let font = skrifa::FontRef::new(&data).ok()?;
        font.table_directory.table_records().iter().map(|r| (Tag::new(&r.tag().to_be_bytes()), r.offset() as usize)).collect()
    };
    let (ascent, descent, gap) = (ASCENT.to_be_bytes(), (-DESCENT).to_be_bytes(), [0, 0]);
    for (tag, at) in tables {
        if tag == Tag::new(b"hhea") {
            // ascender, descender and lineGap at bytes 4 to 10.
            data.get_mut(at + 4..at + 10)?.copy_from_slice(&[ascent, descent, gap].concat());
        } else if tag == Tag::new(b"OS/2") {
            // sTypoAscender, sTypoDescender, sTypoLineGap, usWinAscent and usWinDescent at bytes 68 to 78.
            let win = [ASCENT.unsigned_abs().to_be_bytes(), DESCENT.unsigned_abs().to_be_bytes()];
            data.get_mut(at + 68..at + 78)?.copy_from_slice(&[ascent, descent, gap, win[0], win[1]].concat());
        }
    }
    Some(data)
}

/// A family of [`path_align_font`]: OS/2 cap height 660, H and O.
pub const PATH_ALIGN_ROMAN_FAMILY: &str = "Pathalign Roman Sans";
/// A family of [`path_align_font`]: no cap height, no H or O, and a `head` box above the baseline.
pub const PATH_ALIGN_BARE_FAMILY: &str = "Pathalign Bare Sans";
/// A family of [`path_align_font`]: a `BASE` table with `ideo` at -150 and no `idtp`.
pub const PATH_ALIGN_BASE_FAMILY: &str = "Pathalign Base Sans";
/// A family of [`path_align_font`]: Japanese code page, 永 on the ⌠ outline (ink -51 to 949).
pub const PATH_ALIGN_IDEOGRAPH_FAMILY: &str = "Pathalign Ideograph Sans";
/// A family of [`path_align_font`]: as [`PATH_ALIGN_IDEOGRAPH_FAMILY`], with ┼ on the | outline
/// (ink -250 to 750, one em).
pub const PATH_ALIGN_CROSS_FAMILY: &str = "Pathalign Cross Sans";
/// A family of [`path_align_font`]: Japanese code page, 永 on the H outline (ink 0 to 656), and a
/// typographic box from -100 to 900.
pub const PATH_ALIGN_TYPO_FAMILY: &str = "Pathalign Typo Sans";
/// A family of [`path_align_font`]: as [`PATH_ALIGN_TYPO_FAMILY`], with a typographic box of 0
/// to 0 and an `hhea` box from -100 to 900.
pub const PATH_ALIGN_HHEA_FAMILY: &str = "Pathalign Hhea Sans";
/// A family of [`path_align_font`]: as [`PATH_ALIGN_TYPO_FAMILY`], as a variable font with one
/// weight axis (400–700, named instances Regular and Bold) whose `MVAR` table raises the
/// typographic ascender and descender by 100 at 700: a box from 0 to 1,000 in Bold. It also raises
/// `usWinAscent` by 120 and `usWinDescent` by 80 at 700.
pub const PATH_ALIGN_VARIABLE_FAMILY: &str = "Pathalign Variable Sans";
/// A family of [`path_align_font`]: Japanese code page, with no reference ideograph and no ┼.
pub const PATH_ALIGN_NONE_FAMILY: &str = "Pathalign None Sans";
/// A family of [`path_align_font`]: no cap height, and H and O swapped (H top 668, O top 656).
pub const PATH_ALIGN_LOWER_FAMILY: &str = "Pathalign Lower Sans";
/// A family of [`path_align_font`]: OS/2 cap height 660, O and no H, and a `BASE` table as
/// [`PATH_ALIGN_BASE_FAMILY`]'s.
pub const PATH_ALIGN_CAPITAL_FAMILY: &str = "Pathalign Capital Sans";
/// A family of [`path_align_font`]: as [`PATH_ALIGN_IDEOGRAPH_FAMILY`], with a typographic box
/// from -101 to 1,002: margins of 53 and 50 round 永's ink.
pub const PATH_ALIGN_MARGINS_FAMILY: &str = "Pathalign Margins Sans";
/// A family of [`path_align_font`]: as [`PATH_ALIGN_IDEOGRAPH_FAMILY`], with a typographic box
/// from -101 to 1,003: margins of 54 and 50 round 永's ink.
pub const PATH_ALIGN_UNEVEN_FAMILY: &str = "Pathalign Uneven Sans";
/// A family of [`path_align_font`]: a `BASE` table with `ideo` at -150 and `romn` below it at
/// -200.
pub const PATH_ALIGN_DAMAGED_FAMILY: &str = "Pathalign Damaged Sans";

/// The bundled Source Sans 3 Regular (1,000 units to the em, typographic box -326 to 1,000, `head`
/// box bottom -295, H top 656, O top 668) without its `BASE` table, as one of the
/// `PATH_ALIGN_*_FAMILY` faces, which map x, and H and O except where the family says otherwise.
/// `None` when it can't be built.
pub fn path_align_font(family: &str) -> Option<Vec<u8>> {
    use write_fonts::tables::base::{Axis, Base, BaseCoord, BaseScript, BaseScriptList, BaseScriptRecord, BaseTagList, BaseValues};
    use write_fonts::tables::mvar::{Mvar, ValueRecord};
    use write_fonts::tables::variations::{ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList};
    use write_fonts::types::MajorMinor;

    let typo = family == PATH_ALIGN_TYPO_FAMILY || family == PATH_ALIGN_VARIABLE_FAMILY;
    let ideograph = [PATH_ALIGN_IDEOGRAPH_FAMILY, PATH_ALIGN_CROSS_FAMILY, PATH_ALIGN_MARGINS_FAMILY, PATH_ALIGN_UNEVEN_FAMILY].contains(&family);
    let japanese = typo || ideograph || [PATH_ALIGN_HHEA_FAMILY, PATH_ALIGN_NONE_FAMILY].contains(&family);
    let mut mapping = vec![('x', 'x')];
    match family {
        PATH_ALIGN_BARE_FAMILY => {}
        PATH_ALIGN_LOWER_FAMILY => mapping.extend([('H', 'O'), ('O', 'H')]),
        PATH_ALIGN_CAPITAL_FAMILY => mapping.push(('O', 'O')),
        _ => mapping.extend([('H', 'H'), ('O', 'O')]),
    }
    if ideograph {
        mapping.push(('永', '⌠'));
    }
    if family == PATH_ALIGN_CROSS_FAMILY {
        mapping.push(('┼', '|'));
    }
    if typo || family == PATH_ALIGN_HHEA_FAMILY {
        mapping.push(('永', 'H'));
    }
    let mut data = remapped_source_sans(family, &format!("{}-Regular", family.replace(' ', "")), &mapping)?;
    let tables: Vec<(Tag, usize)> = {
        let font = skrifa::FontRef::new(&data).ok()?;
        font.table_directory.table_records().iter().map(|r| (Tag::new(&r.tag().to_be_bytes()), r.offset() as usize)).collect()
    };
    for (tag, at) in tables {
        if tag == Tag::new(b"OS/2") {
            if japanese {
                // ulCodePageRange1 at bytes 78 to 82: bit 17, JIS/Japan.
                data.get_mut(at + 78..at + 82)?.copy_from_slice(&(1_u32 << 17).to_be_bytes());
            }
            if typo {
                // sTypoAscender and sTypoDescender at bytes 68 to 72.
                data.get_mut(at + 68..at + 72)?.copy_from_slice(&[900_i16.to_be_bytes(), (-100_i16).to_be_bytes()].concat());
            }
            if family == PATH_ALIGN_HHEA_FAMILY {
                data.get_mut(at + 68..at + 72)?.copy_from_slice(&[0, 0, 0, 0]);
            }
            if family == PATH_ALIGN_MARGINS_FAMILY || family == PATH_ALIGN_UNEVEN_FAMILY {
                let top: i16 = if family == PATH_ALIGN_MARGINS_FAMILY { 1002 } else { 1003 };
                data.get_mut(at + 68..at + 72)?.copy_from_slice(&[top.to_be_bytes(), (-101_i16).to_be_bytes()].concat());
            }
            if family == PATH_ALIGN_BARE_FAMILY || family == PATH_ALIGN_LOWER_FAMILY {
                // sCapHeight at bytes 88 to 90.
                data.get_mut(at + 88..at + 90)?.copy_from_slice(&0_i16.to_be_bytes());
            }
        } else if tag == Tag::new(b"hhea") && family == PATH_ALIGN_HHEA_FAMILY {
            // ascender and descender at bytes 4 to 8.
            data.get_mut(at + 4..at + 8)?.copy_from_slice(&[900_i16.to_be_bytes(), (-100_i16).to_be_bytes()].concat());
        } else if tag == Tag::new(b"head") && family == PATH_ALIGN_BARE_FAMILY {
            // yMin at bytes 38 to 40.
            data.get_mut(at + 38..at + 40)?.copy_from_slice(&10_i16.to_be_bytes());
        }
    }
    // Source Sans 3's own `BASE` table (`ideo` -170) is left out.
    let font = skrifa::FontRef::new(&data).ok()?;
    let mut builder = FontBuilder::new();
    if [PATH_ALIGN_BASE_FAMILY, PATH_ALIGN_CAPITAL_FAMILY, PATH_ALIGN_DAMAGED_FAMILY].contains(&family) {
        let romn = if family == PATH_ALIGN_DAMAGED_FAMILY { -200 } else { 0 };
        let tags = BaseTagList::new([b"ideo", b"romn"].map(Tag::new).to_vec());
        let values = BaseValues::new(1, [-150, romn].map(BaseCoord::format_1).to_vec());
        let latn = BaseScriptRecord::new(Tag::new(b"latn"), BaseScript::new(Some(values), None, vec![]));
        let axis = Axis::new(Some(tags), BaseScriptList::new(vec![latn]));
        builder.add_table(&Base::new(Some(axis), None)).ok()?;
    }
    if family == PATH_ALIGN_VARIABLE_FAMILY {
        let region = VariationRegion::new(vec![RegionAxisCoordinates::new(F2Dot14::from_f32(0.0), F2Dot14::from_f32(1.0), F2Dot14::from_f32(1.0))]);
        // Four delta sets (hasc, hdsc, hcla, hcld) of one 16-bit delta each for the one region.
        let deltas = [100_i16, 100, 120, 80].map(i16::to_be_bytes).concat();
        let data = ItemVariationData::new(4, 1, vec![0], deltas);
        let store = ItemVariationStore::new(VariationRegionList::new(1, vec![region]), vec![Some(data)]);
        let records = vec![
            ValueRecord::new(Tag::new(b"hasc"), 0, 0),
            ValueRecord::new(Tag::new(b"hcla"), 0, 2),
            ValueRecord::new(Tag::new(b"hcld"), 0, 3),
            ValueRecord::new(Tag::new(b"hdsc"), 0, 1),
        ];
        let axis = VariationAxisRecord {
            axis_tag: Tag::new(b"wght"),
            min_value: Fixed::from_i32(400),
            default_value: Fixed::from_i32(400),
            max_value: Fixed::from_i32(700),
            flags: 0,
            axis_name_id: NameId::new(256),
        };
        let instance = |name: u16, wght: i32| InstanceRecord {
            subfamily_name_id: NameId::new(name),
            flags: 0,
            coordinates: vec![Fixed::from_i32(wght)],
            post_script_name_id: None,
        };
        let fvar = Fvar::new(AxisInstanceArrays::new(vec![axis], vec![instance(257, 400), instance(258, 700)]));
        let name = name_table(&[
            (1, family),
            (2, "Regular"),
            (4, "Pathalign Variable Sans Regular"),
            (6, "PathalignVariableSans-Regular"),
            (256, "Weight"),
            (257, "Regular"),
            (258, "Bold"),
        ])?;
        builder.add_raw(Tag::new(b"name"), name);
        builder.add_table(&fvar).ok()?.add_table(&Mvar::new(MajorMinor::VERSION_1_0, Some(store), records)).ok()?;
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) && tag != Tag::new(b"BASE") {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`soft_hyphen_outline_font`].
pub const SOFT_HYPHEN_OUTLINE_FAMILY: &str = "Soft Hyphen Profile Sans";

/// A face that maps the invisible soft hyphen to the bundled hyphen outline.
pub fn soft_hyphen_outline_font() -> Option<Vec<u8>> {
    use write_fonts::tables::cmap::Cmap;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let mappings = [('A', 'A'), ('V', 'V'), ('-', '-'), ('\u{00AD}', '-')]
        .into_iter()
        .map(|(c, source)| Some((c, write_fonts::types::GlyphId::new(charmap.map(source)?.to_u32()))));
    let cmap = Cmap::from_mappings(mappings.collect::<Option<Vec<_>>>()?).ok()?;
    let family = SOFT_HYPHEN_OUTLINE_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Soft Hyphen Profile Sans Regular"), (6, "SoftHyphenProfileSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&cmap).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"GPOS") && tag != Tag::new(b"kern") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The bundled Source Sans 3 Regular as family [`PAIR_KERNING_FAMILY`], its `GPOS` replaced by two
/// `kern` pairs, A followed by V and S followed by S: each takes 60 units off the first glyph's
/// advance (the pair's first value record) and moves the second 100 units left (its second).
/// `None` when it can't be built.
pub fn pair_kerning_font() -> Option<Vec<u8>> {
    pair_font(PAIR_KERNING_FAMILY, "PairtestSans-Regular", b"kern", 0)
}

/// The family of [`raised_pair_font`].
pub const RAISED_PAIR_FAMILY: &str = "Raisedtest Sans";

/// [`pair_kerning_font`] as family [`RAISED_PAIR_FAMILY`], whose pairs also move the second glyph 50
/// units up. `None` when it can't be built.
pub fn raised_pair_font() -> Option<Vec<u8>> {
    pair_font(RAISED_PAIR_FAMILY, "RaisedtestSans-Regular", b"kern", 50)
}

/// The family of [`proportional_pair_font`].
pub const PROPORTIONAL_PAIR_FAMILY: &str = "Palttest Sans";

/// [`pair_kerning_font`] as family [`PROPORTIONAL_PAIR_FAMILY`], with its pairs under `palt`: they
/// change widths that are not pair kerning. `None` when it can't be built.
pub fn proportional_pair_font() -> Option<Vec<u8>> {
    pair_font(PROPORTIONAL_PAIR_FAMILY, "PalttestSans-Regular", b"palt", 0)
}

/// The font of [`pair_kerning_font`] as `family`, its pairs under the feature `tag` and moving the
/// second glyph `rise` units up.
fn pair_font(family: &str, postscript: &str, tag: &[u8; 4], rise: i16) -> Option<Vec<u8>> {
    use write_fonts::tables::gpos::{Gpos, PairPos, PairSet, PairValueRecord, PositionLookup, PositionLookupList, ValueRecord};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let moved = || ValueRecord::new().with_x_placement(-100).with_y_placement(rise);
    let pair = |second| PairValueRecord::new(second, ValueRecord::new().with_x_advance(-60), moved());
    let mut pairs = [(gid('A')?, gid('V')?), (gid('S')?, gid('S')?)];
    pairs.sort_by_key(|p| p.0);
    let coverage = CoverageFormat1::new(pairs.iter().map(|p| p.0).collect());
    let pos = PairPos::format_1(coverage.into(), pairs.iter().map(|p| PairSet::new(vec![pair(p.1)])).collect());
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0])), vec![]))]);
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(tag), Feature::new(None, vec![0]))]);
    let lookups = PositionLookupList::new(vec![PositionLookup::Pair(Lookup::new(Default::default(), vec![pos]))]);
    let name = name_table(&[(1, family), (2, "Regular"), (4, &format!("{family} Regular")), (6, postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&Gpos::new(scripts, features, lookups)).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"kern") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`positive_kerning_font`].
pub const POSITIVE_KERNING_FAMILY: &str = "Poskern Sans";

/// The units [`positive_kerning_font`] adds to the advance of an i that another i follows.
pub const POSITIVE_KERNING_UNITS: i16 = 120;

/// The bundled Source Sans 3 Regular as family [`POSITIVE_KERNING_FAMILY`], its `GPOS` replaced by
/// one `kern` pair, i followed by i, that adds [`POSITIVE_KERNING_UNITS`] to the first glyph's
/// advance. `None` when it can't be built.
pub fn positive_kerning_font() -> Option<Vec<u8>> {
    use write_fonts::tables::gpos::{Gpos, PairPos, PairSet, PairValueRecord, PositionLookup, PositionLookupList, ValueRecord};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let i = GlyphId16::new(u16::try_from(font.charmap().map('i')?.to_u32()).ok()?);
    let record = PairValueRecord::new(i, ValueRecord::new().with_x_advance(POSITIVE_KERNING_UNITS), ValueRecord::new());
    let coverage = CoverageFormat1::new(vec![i]);
    let pos = PairPos::format_1(coverage.into(), vec![PairSet::new(vec![record])]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0])), vec![]))]);
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"kern"), Feature::new(None, vec![0]))]);
    let lookups = PositionLookupList::new(vec![PositionLookup::Pair(Lookup::new(Default::default(), vec![pos]))]);
    let family = POSITIVE_KERNING_FAMILY;
    let name = name_table(&[(1, family), (2, "Regular"), (4, "Poskern Sans Regular"), (6, "PoskernSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&Gpos::new(scripts, features, lookups)).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"kern") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`space_kerning_font`].
pub const SPACE_KERNING_FAMILY: &str = "Spacekern Sans";

/// The units [`space_kerning_font`] adds to the advance of an i that a space follows.
pub const SPACE_KERNING_UNITS: i16 = 130;

/// The bundled Source Sans 3 Regular as family [`SPACE_KERNING_FAMILY`], its `GPOS` replaced by one
/// `kern` pair, i followed by a space, that adds [`SPACE_KERNING_UNITS`] to the first glyph's
/// advance. `None` when it can't be built.
pub fn space_kerning_font() -> Option<Vec<u8>> {
    space_kerned_font(SPACE_KERNING_FAMILY, "Spacekern", SPACE_KERNING_UNITS)
}

/// The family of [`space_narrowing_font`].
pub const SPACE_NARROWING_FAMILY: &str = "Spacenarrow Sans";

/// The units [`space_narrowing_font`] takes off the advance of an i that a space follows.
pub const SPACE_NARROWING_UNITS: i16 = 130;

/// [`space_kerning_font`] as family [`SPACE_NARROWING_FAMILY`], its pair taking
/// [`SPACE_NARROWING_UNITS`] off the first glyph's advance instead. `None` when it can't be built.
pub fn space_narrowing_font() -> Option<Vec<u8>> {
    space_kerned_font(SPACE_NARROWING_FAMILY, "Spacenarrow", -SPACE_NARROWING_UNITS)
}

/// The bundled Source Sans 3 Regular as `family` (`short` Sans in its PostScript name), its `GPOS`
/// replaced by one `kern` pair, i followed by a space, that adds `units` to the first glyph's
/// advance.
fn space_kerned_font(family: &str, short: &str, units: i16) -> Option<Vec<u8>> {
    use write_fonts::tables::gpos::{Gpos, PairPos, PairSet, PairValueRecord, PositionLookup, PositionLookupList, ValueRecord};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::GlyphId16;

    const BASE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).ok()?;
    let charmap = font.charmap();
    let gid = |c| Some(GlyphId16::new(u16::try_from(charmap.map(c)?.to_u32()).ok()?));
    let (i, space) = (gid('i')?, gid(' ')?);
    let record = PairValueRecord::new(space, ValueRecord::new().with_x_advance(units), ValueRecord::new());
    let coverage = CoverageFormat1::new(vec![i]);
    let pos = PairPos::format_1(coverage.into(), vec![PairSet::new(vec![record])]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0])), vec![]))]);
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"kern"), Feature::new(None, vec![0]))]);
    let lookups = PositionLookupList::new(vec![PositionLookup::Pair(Lookup::new(Default::default(), vec![pos]))]);
    let (full, ps) = (format!("{family} Regular"), format!("{short}Sans-Regular"));
    let name = name_table(&[(1, family), (2, "Regular"), (4, &full), (6, &ps)])?;
    let mut builder = FontBuilder::new();
    builder.add_table(&Gpos::new(scripts, features, lookups)).ok()?;
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if tag != Tag::new(b"kern") && !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`twin_font`]: two versions of one family and style.
pub const TWIN_FAMILY: &str = "Twintest Sans";

/// The version strings of [`twin_font`]'s older and newer face.
pub const TWIN_VERSIONS: [&str; 2] = ["Version 1.000", "Version 2.000"];

/// A face of family [`TWIN_FAMILY`], style Regular, in version [`TWIN_VERSIONS`]`[0]` (the bundled
/// Source Sans 3 Regular) or, `newer`, `[1]` (the bundled Inter Regular): one name, two sets of
/// glyphs, as a font library that keeps an old version beside a new one has. `None` when it can't
/// be built.
pub fn twin_font(newer: bool) -> Option<Vec<u8>> {
    const OLDER: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    const NEWER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
    let font = skrifa::FontRef::new(if newer { NEWER } else { OLDER }).ok()?;
    let version = TWIN_VERSIONS[usize::from(newer)];
    let name = name_table(&[(1, TWIN_FAMILY), (2, "Regular"), (4, "Twintest Sans Regular"), (5, version), (6, "TwintestSans-Regular")])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The names of a [`named_copy`]: family, style, version string and PostScript name.
pub type CopyNames<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The bundled Source Sans 3 Regular or, `inter`, the bundled Inter Regular (glyphs of other
/// widths) under `names`, as an installed copy of a font: a font library can keep copies whose
/// names differ only in case or punctuation, or whose family and style are one but whose PostScript
/// names or versions differ. `None` when it can't be built.
pub fn named_copy(inter: bool, (family, style, version, postscript): CopyNames<'_>) -> Option<Vec<u8>> {
    const SOURCE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
    let font = skrifa::FontRef::new(if inter { INTER } else { SOURCE }).ok()?;
    let full = format!("{family} {style}");
    let name = name_table(&[(1, family), (2, style), (4, &full), (5, version), (6, postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// How [`family_style`] names and describes a face.
#[derive(Clone, Copy)]
pub struct FamilyStyle<'a> {
    /// Its style (name ID 17).
    pub style: &'a str,
    /// Its legacy family and style (name IDs 1 and 2).
    pub legacy: (&'a str, &'a str),
    /// Its PostScript name (name ID 6).
    pub postscript: &'a str,
    /// Its OS/2 weight class.
    pub weight: u16,
    /// Whether its OS/2 table says italic.
    pub italic: bool,
}

/// The bundled Source Sans 3 Regular as the face `face` of `family` (name ID 16), as families with
/// styles beyond Regular, Italic, Bold and Bold Italic are: each such style has a legacy family of
/// its own. `None` when it can't be built.
pub fn family_style(family: &str, face: FamilyStyle<'_>) -> Option<Vec<u8>> {
    family_style_version(family, face, "Version 1.000")
}

/// [`family_style`] in version `version` (name ID 5).
pub fn family_style_version(family: &str, face: FamilyStyle<'_>, version: &str) -> Option<Vec<u8>> {
    const SOURCE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(SOURCE).ok()?;
    let full = format!("{family} {}", face.style);
    let (legacy_family, legacy_style) = face.legacy;
    let names = [(1, legacy_family), (2, legacy_style), (4, &full), (5, version), (6, face.postscript), (16, family), (17, face.style)];
    let mut os2 = font.table_data(skrifa::Tag::new(b"OS/2"))?.as_bytes().to_vec();
    os2.get_mut(4..6)?.copy_from_slice(&face.weight.to_be_bytes());
    // fsSelection: bit 0 is italic, bit 6 regular.
    let selection: u16 = if face.italic { 1 } else { 1 << 6 };
    os2.get_mut(62..64)?.copy_from_slice(&selection.to_be_bytes());
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name_table(&names)?);
    builder.add_raw(Tag::new(b"OS/2"), os2);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The bundled Source Sans 3 Regular as an installed face of `family` in `style` with PostScript
/// name `postscript`, whose family also has the Japanese name `local` (a Windows Japanese family
/// record, name ID 1), as fonts made for Japanese have. `None` when it can't be built.
pub fn localized_font(family: &str, local: &str, style: &str, postscript: &str) -> Option<Vec<u8>> {
    const ENGLISH: u16 = 0x0409;
    const JAPANESE: u16 = 0x0411;
    let full = format!("{family} {style}");
    multilingual_font(&[(ENGLISH, 1, family), (ENGLISH, 2, style), (ENGLISH, 4, &full), (ENGLISH, 6, postscript), (JAPANESE, 1, local)])
}

/// The bundled Source Sans 3 Regular with a `name` table of Windows records (language id, name id,
/// string), for a font named in several languages. `None` when it can't be built.
pub fn multilingual_font(records: &[(u16, u16, &str)]) -> Option<Vec<u8>> {
    const SOURCE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(SOURCE).ok()?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), crate::file_font::localized_name_table(records)?);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The family of [`numbered_font`]: styles numbered W3 and W6, and no Regular.
pub const NUMBERED_FAMILY: &str = "Numtest Mincho";

/// A face of family [`NUMBERED_FAMILY`] in `style` (`W3` or `W6`; the bundled Source Sans 3
/// Regular renamed), as families whose styles are numbered have, with no Regular among them.
/// `None` when it can't be built.
pub fn numbered_font(style: &str) -> Option<Vec<u8>> {
    const FACE: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(FACE).ok()?;
    let full = format!("{NUMBERED_FAMILY} {style}");
    let postscript = format!("NumtestMincho-{style}");
    let name = name_table(&[(1, NUMBERED_FAMILY), (2, style), (4, &full), (5, "Version 1.000"), (6, &postscript)])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The character whose glyph [`colour_bitmap_font`] draws as a colour bitmap.
pub const COLOUR_CHAR: char = 'E';

/// The colour of [`colour_bitmap_font`]'s bitmap in its largest strike (RGBA); the `sbix` font's
/// smaller strike is [`COLOUR_SMALL`].
pub const COLOUR_LARGE: [u8; 4] = [255, 0, 0, 255];

/// The colour of the `sbix` font's smaller strike.
pub const COLOUR_SMALL: [u8; 4] = [0, 0, 255, 255];

/// The pixels per em of [`colour_bitmap_font`]'s largest strike: its square bitmap is one em wide.
pub const COLOUR_PPEM: u8 = 16;

/// Where [`colour_bitmap_font`]`(false)`'s (`CBDT`) bitmap sits, in pixels: its left edge right of
/// the glyph's origin, its top edge above the baseline.
pub const COLOUR_CBDT_BEARINGS: (i8, i8) = (2, 12);

/// The family of [`colour_bitmap_font`] (`sbix`, or `CBDT`).
pub fn colour_bitmap_family(sbix: bool) -> &'static str {
    if sbix { "Sbixtest Emoji" } else { "Cbdttest Emoji" }
}

/// The bundled Source Sans 3 Regular as family [`colour_bitmap_family`], [`COLOUR_CHAR`] a solid
/// square colour bitmap one em wide: in `sbix` strikes of [`COLOUR_PPEM`] ([`COLOUR_LARGE`]) and
/// half that ([`COLOUR_SMALL`]), each with no origin offset, or (`sbix` false) in one `CBDT`
/// strike of [`COLOUR_PPEM`] ([`COLOUR_LARGE`], bearings [`COLOUR_CBDT_BEARINGS`]). Its outline
/// stays too. Tables written from the OpenType specification. `None` when it can't be built.
pub fn colour_bitmap_font(sbix: bool) -> Option<Vec<u8>> {
    colour_bitmap_font_with(sbix, &solid_png(COLOUR_PPEM.into(), COLOUR_LARGE))
}

/// [`colour_bitmap_font`] with `png` as the bitmap of its largest strike (a malformed one, say).
pub fn colour_bitmap_font_with(sbix: bool, png: &[u8]) -> Option<Vec<u8>> {
    colour_bitmap_font_as(colour_bitmap_family(sbix), sbix, png)
}

/// [`colour_bitmap_font_with`] as `family`.
pub fn colour_bitmap_font_as(family: &str, sbix: bool, png: &[u8]) -> Option<Vec<u8>> {
    if sbix {
        let small = solid_png((COLOUR_PPEM / 2).into(), COLOUR_SMALL);
        let picture = |png| [(COLOUR_CHAR, SbixRecord::Png(png, (0, 0)))];
        return sbix_font(family, &[(COLOUR_PPEM / 2, &picture(&small)), (COLOUR_PPEM, &picture(png))]);
    }
    let (cblc, cbdt) = cbdt_tables(source_sans_gid(COLOUR_CHAR)?, png);
    source_sans_with(family, vec![(Tag::new(b"CBLC"), cblc), (Tag::new(b"CBDT"), cbdt)])
}

/// A face named `family` that maps [`COLOUR_CHAR`] to a glyph with no outline and `png` as its `sbix`
/// bitmap, the glyph that shapers also put in place of format characters, and `F` to its letter.
/// `None` when it can't be built.
pub fn colour_bitmap_font_without_outline(family: &str, png: &[u8]) -> Option<Vec<u8>> {
    let bitmaps = sbix_font(family, &[(COLOUR_PPEM, &[(' ', SbixRecord::Png(png, (0, 0)))])])?;
    let sbix = skrifa::FontRef::new(&bitmaps).ok()?.table_data(skrifa::Tag::new(b"sbix"))?.as_bytes().to_vec();
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let mapped = remapped_source_sans(family, &postscript, &[(COLOUR_CHAR, ' '), (' ', ' '), ('F', 'F')])?;
    with_tables(&mapped, &[(b"sbix", Some(sbix))])
}

/// A glyph's record in a strike of [`sbix_font`].
#[derive(Clone, Copy)]
pub enum SbixRecord<'a> {
    /// A PNG, its bottom left corner this many pixels right of and above its default place.
    Png(&'a [u8], (i16, i16)),
    /// No picture: a graphic type (`dupe`, `flip`) and the character whose glyph it names.
    Named(&'a [u8; 4], char),
    /// Any graphic type and data.
    Raw(&'a [u8; 4], &'a [u8]),
}

/// The bundled Source Sans 3 Regular as `family` with an `sbix` table of `strikes`: the pixels per
/// em of each and its glyphs' records, by character. The outlines stay too. `None` when it can't be
/// built, as with two records for a glyph in one strike.
pub fn sbix_font(family: &str, strikes: &[(u8, &[(char, SbixRecord<'_>)])]) -> Option<Vec<u8>> {
    let mut tables = vec![];
    for (ppem, records) in strikes {
        let mut glyphs = std::collections::BTreeMap::new();
        for (ch, record) in *records {
            let mut bytes = Vec::new();
            match record {
                SbixRecord::Png(png, (x, y)) => {
                    bytes.extend(x.to_be_bytes());
                    bytes.extend(y.to_be_bytes());
                    bytes.extend(b"png ");
                    bytes.extend(*png);
                }
                SbixRecord::Named(kind, target) => {
                    bytes.extend([0, 0, 0, 0]);
                    bytes.extend(*kind);
                    bytes.extend(source_sans_gid(*target)?.to_be_bytes());
                }
                SbixRecord::Raw(kind, data) => {
                    bytes.extend([0, 0, 0, 0]);
                    bytes.extend(*kind);
                    bytes.extend(*data);
                }
            }
            if glyphs.insert(source_sans_gid(*ch)?, bytes).is_some() {
                return None;
            }
        }
        tables.push((*ppem, glyphs));
    }
    let count = skrifa::FontRef::new(SOURCE_SANS).ok()?.maxp().ok()?.num_glyphs();
    source_sans_with(family, vec![(Tag::new(b"sbix"), sbix_table(count, &tables))])
}

/// The bundled Source Sans 3 Regular as `family`, with `tables` added.
fn source_sans_with(family: &str, tables: Vec<(Tag, Vec<u8>)>) -> Option<Vec<u8>> {
    let font = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let ps = family.replace(' ', "");
    let name = name_table(&[(1, family), (2, "Regular"), (4, &format!("{family} Regular")), (6, &format!("{ps}-Regular"))])?;
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    for (tag, table) in tables {
        builder.add_raw(tag, table);
    }
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// An `sbix` table of `strikes` for a font of `glyphs` glyphs: each its ppem and the records (origin
/// offsets, graphic type, data) of the glyphs it holds any for.
fn sbix_table(glyphs: u16, strikes: &[(u8, std::collections::BTreeMap<u16, Vec<u8>>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(1u16.to_be_bytes()); // version
    out.extend(1u16.to_be_bytes()); // flags
    out.extend((strikes.len() as u32).to_be_bytes());
    let header = 8 + 4 * strikes.len();
    let mut data = Vec::new();
    for (ppem, records) in strikes {
        out.extend(((header + data.len()) as u32).to_be_bytes());
        let offsets = 4 + 4 * (usize::from(glyphs) + 1);
        let mut strike = Vec::new();
        strike.extend(u16::from(*ppem).to_be_bytes());
        strike.extend(72u16.to_be_bytes()); // ppi
        // Glyph data offsets: a glyph without a record starts where the next one does.
        let mut at = offsets;
        for g in 0..=glyphs {
            strike.extend((at as u32).to_be_bytes());
            at += records.get(&g).map_or(0, Vec::len);
        }
        strike.extend(records.values().flatten());
        data.extend(strike);
    }
    out.extend(data);
    out
}

/// `CBLC` and `CBDT` tables of one strike of [`COLOUR_PPEM`] holding `png` for glyph `gid`
/// (index subtable format 1, glyph data format 17).
fn cbdt_tables(gid: u16, png: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let ppem = COLOUR_PPEM;
    let mut cbdt = Vec::new();
    cbdt.extend(3u16.to_be_bytes());
    cbdt.extend(0u16.to_be_bytes());
    // Small glyph metrics: height, width, bearing x, bearing y, advance.
    let (bx, by) = COLOUR_CBDT_BEARINGS;
    cbdt.extend([ppem, ppem, bx as u8, by as u8, ppem]);
    cbdt.extend((png.len() as u32).to_be_bytes());
    cbdt.extend(png);
    let mut cblc = Vec::new();
    cblc.extend(3u16.to_be_bytes());
    cblc.extend(0u16.to_be_bytes());
    cblc.extend(1u32.to_be_bytes()); // numSizes
    let array = 8 + 48;
    let subtable = 8;
    let index_size = subtable + 8 + 2 * 4;
    cblc.extend((array as u32).to_be_bytes());
    cblc.extend((index_size as u32).to_be_bytes());
    cblc.extend(1u32.to_be_bytes()); // numberOfIndexSubTables
    cblc.extend(0u32.to_be_bytes()); // colorRef
    // Horizontal and vertical line metrics.
    let line = [ppem as i8, 0, ppem as i8, 1, 0, 0, 0, 0, 0, 0, 0, 0].map(|v| v as u8);
    cblc.extend(line);
    cblc.extend(line);
    cblc.extend(gid.to_be_bytes());
    cblc.extend(gid.to_be_bytes());
    cblc.extend([ppem, ppem, 32, 1]); // ppem x, ppem y, bit depth, flags (horizontal)
    // The index subtable array, then the subtable: format 1, image format 17, its data at 4.
    cblc.extend(gid.to_be_bytes());
    cblc.extend(gid.to_be_bytes());
    cblc.extend((subtable as u32).to_be_bytes());
    cblc.extend(1u16.to_be_bytes());
    cblc.extend(17u16.to_be_bytes());
    cblc.extend(4u32.to_be_bytes());
    cblc.extend(0u32.to_be_bytes());
    cblc.extend(((cbdt.len() - 4) as u32).to_be_bytes());
    (cblc, cbdt)
}

/// A `side`×`side` PNG of one colour (RGBA), written uncompressed (stored deflate blocks).
pub fn solid_png(side: u32, rgba: [u8; 4]) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for b in bytes {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    }
    // Each row: filter type 0 (none), then its pixels.
    let row: Vec<u8> = std::iter::once(0).chain(rgba.repeat(side as usize)).collect();
    let raw = row.repeat(side as usize);
    let (mut a, mut b) = (1u32, 0u32);
    for v in &raw {
        a = (a + u32::from(*v)) % 65521;
        b = (b + a) % 65521;
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(0xffff).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        let n = block.len() as u16;
        zlib.extend(n.to_le_bytes());
        zlib.extend((!n).to_le_bytes());
        zlib.extend(*block);
    }
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(side.to_be_bytes());
    ihdr.extend(side.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]); // 8 bits, RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The palette of [`colr_font`] (palette 0, RGBA): its indices 0, 1 and 2.
pub const COLR_RED: [u8; 4] = [255, 0, 0, 255];
pub const COLR_BLUE: [u8; 4] = [0, 0, 255, 255];
pub const COLR_GREEN: [u8; 4] = [0, 255, 0, 255];

/// The character whose glyph [`colr_font`]`(true)` paints with a sweep gradient.
pub const COLR_SWEEP_CHAR: char = 'S';

/// The family of [`colr_font`] (COLRv1, or v0).
pub fn colr_family(v1: bool) -> &'static str {
    if v1 { "Colrtest Paints" } else { "Colrtest Layers" }
}

/// The glyph ids of `chars` in the bundled Source Sans 3.
fn source_sans_gids<const N: usize>(chars: [char; N]) -> Option<[u16; N]> {
    let font = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let mut gids = [0; N];
    for (gid, ch) in gids.iter_mut().zip(chars) {
        *gid = u16::try_from(font.charmap().map(ch)?.to_u32()).ok()?;
    }
    Some(gids)
}

/// The bundled Source Sans 3 Regular, which most of these fonts are made from.
pub const SOURCE_SANS: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");

/// The bundled Source Sans 3 Regular as family [`colr_family`], with `COLR` and `CPAL` tables
/// written from the OpenType specification, palette 0 [`COLR_RED`], [`COLR_BLUE`], [`COLR_GREEN`].
/// v0: [`COLOUR_CHAR`] is the outline of `O` in red, then that of `I` in the foreground colour
/// (palette index 0xFFFF). v1: [`COLOUR_CHAR`] is, in a clip box, `O` filled with a linear
/// gradient red → blue, `I` scaled by a half about the origin with a radial gradient blue → green,
/// and `-` in green composited with Multiply over `-` in red; [`COLR_SWEEP_CHAR`] is `O` with a
/// sweep gradient red → blue. Their outlines stay. `None` when it can't be built.
pub fn colr_font(v1: bool) -> Option<Vec<u8>> {
    use write_fonts::tables::colr::{
        BaseGlyph, BaseGlyphList, BaseGlyphPaint, Clip, ClipBox, ClipList, ColorLine, ColorStop, Colr, CompositeMode, Extend, Layer, LayerList, Paint,
    };
    use write_fonts::types::{FWord, GlyphId16, UfWord};
    let [base, sweep, o, i, dash] = source_sans_gids([COLOUR_CHAR, COLR_SWEEP_CHAR, 'O', 'I', '-'])?;
    let (base, sweep, o, i, dash) = (GlyphId16::new(base), GlyphId16::new(sweep), GlyphId16::new(o), GlyphId16::new(i), GlyphId16::new(dash));
    let colr = if v1 {
        let one = F2Dot14::from_f32(1.0);
        let line = |from: u16, to: u16| {
            ColorLine::new(Extend::Pad, 2, vec![ColorStop::new(F2Dot14::from_f32(0.0), from, one), ColorStop::new(one, to, one)])
        };
        let w = FWord::new;
        let layers = vec![
            Paint::glyph(Paint::linear_gradient(line(0, 1), w(0), w(0), w(500), w(0), w(0), w(500)), o),
            Paint::scale_uniform(
                Paint::glyph(Paint::radial_gradient(line(1, 2), w(250), w(300), UfWord::new(0), w(250), w(300), UfWord::new(300)), i),
                F2Dot14::from_f32(0.5),
            ),
            Paint::composite(Paint::glyph(Paint::solid(2, one), dash), CompositeMode::Multiply, Paint::glyph(Paint::solid(0, one), dash)),
        ];
        let mut colr = Colr::new(0, None, None, 0);
        colr.layer_list = Some(LayerList::new(layers.len() as u32, layers)).into();
        let mut glyphs = vec![
            BaseGlyphPaint::new(base, Paint::colr_layers(3, 0)),
            BaseGlyphPaint::new(sweep, Paint::glyph(Paint::sweep_gradient(line(0, 1), w(250), w(300), F2Dot14::from_f32(0.0), one), o)),
        ];
        glyphs.sort_by_key(|g| g.glyph_id);
        colr.base_glyph_list = Some(BaseGlyphList::new(glyphs.len() as u32, glyphs)).into();
        let clip = ClipBox::format_1(w(-50), w(-250), w(750), w(800));
        colr.clip_list = Some(ClipList::new(1, 1, vec![Clip::new(base, base, clip)])).into();
        colr
    } else {
        Colr::new(1, Some(vec![BaseGlyph::new(base, 0, 2)]), Some(vec![Layer::new(o, 0), Layer::new(i, 0xFFFF)]), 2)
    };
    colr_font_with(colr_family(v1), &colr)
}

/// The family of [`colr_clipped_font`].
pub const COLR_CLIPPED_FAMILY: &str = "Colrtest Clipped";

/// [`colr_font`] (v1) as family [`COLR_CLIPPED_FAMILY`], with [`COLOUR_CHAR`] as `O` in red inside
/// a clip box that ends at x = 300 font units, so the box cuts the `O` in two. `None` when it
/// can't be built.
pub fn colr_clipped_font() -> Option<Vec<u8>> {
    use write_fonts::tables::colr::{BaseGlyphList, BaseGlyphPaint, Clip, ClipBox, ClipList, Colr, Paint};
    use write_fonts::types::{FWord, GlyphId16};
    let [base, o] = source_sans_gids([COLOUR_CHAR, 'O'])?;
    let (base, o) = (GlyphId16::new(base), GlyphId16::new(o));
    let mut colr = Colr::new(0, None, None, 0);
    let glyphs = vec![BaseGlyphPaint::new(base, Paint::glyph(Paint::solid(0, F2Dot14::from_f32(1.0)), o))];
    colr.base_glyph_list = Some(BaseGlyphList::new(1, glyphs)).into();
    let clip = ClipBox::format_1(FWord::new(-50), FWord::new(-250), FWord::new(300), FWord::new(800));
    colr.clip_list = Some(ClipList::new(1, 1, vec![Clip::new(base, base, clip)])).into();
    colr_font_with(COLR_CLIPPED_FAMILY, &colr)
}

/// [`colr_font`] (v1) as `family`, with [`COLOUR_CHAR`] as `O` in red at `alpha`. `None` when it
/// can't be built.
pub fn colr_alpha_font(family: &str, alpha: f32) -> Option<Vec<u8>> {
    use write_fonts::tables::colr::{BaseGlyphList, BaseGlyphPaint, Colr, Paint};
    use write_fonts::types::GlyphId16;
    let [base, o] = source_sans_gids([COLOUR_CHAR, 'O'])?;
    let mut colr = Colr::new(0, None, None, 0);
    let paint = Paint::glyph(Paint::solid(0, F2Dot14::from_f32(alpha)), GlyphId16::new(o));
    colr.base_glyph_list = Some(BaseGlyphList::new(1, vec![BaseGlyphPaint::new(GlyphId16::new(base), paint)])).into();
    colr_font_with(family, &colr)
}

/// [`colr_font`] (v1) as `family`, with a [`COLOUR_CHAR`] whose paint graph paints the glyph
/// itself, so its layers don't read. `None` when it can't be built.
pub fn colr_loop_font(family: &str) -> Option<Vec<u8>> {
    use write_fonts::tables::colr::{BaseGlyphList, BaseGlyphPaint, Colr, Paint};
    use write_fonts::types::GlyphId16;
    let base = GlyphId16::new(source_sans_gid(COLOUR_CHAR)?);
    let mut colr = Colr::new(0, None, None, 0);
    colr.base_glyph_list = Some(BaseGlyphList::new(1, vec![BaseGlyphPaint::new(base, Paint::colr_glyph(base))])).into();
    colr_font_with(family, &colr)
}

/// What the color art of [`clear_color_hyphen_font`]'s hyphen is.
#[derive(Clone, Copy, Debug)]
pub enum ClearArt {
    /// The space's empty outline in red.
    Empty,
    /// The hyphen's outline in a transparent red.
    Transparent,
    /// The hyphen's outline in red, outside the glyph's clip box.
    Clipped,
}

/// The bundled Source Sans 3 Regular as `family` with color art that draws nothing for `-`. The
/// glyph keeps its outline. `None` when it can't be built.
pub fn clear_color_hyphen_font(family: &str, art: ClearArt) -> Option<Vec<u8>> {
    use write_fonts::tables::colr::{BaseGlyphList, BaseGlyphPaint, Clip, ClipBox, ClipList, Colr, Paint};
    use write_fonts::types::{FWord, GlyphId16};
    let [dash, space] = source_sans_gids(['-', ' '])?;
    let dash = GlyphId16::new(dash);
    let mut colr = Colr::new(0, None, None, 0);
    let shape = if matches!(art, ClearArt::Empty) { GlyphId16::new(space) } else { dash };
    let alpha = if matches!(art, ClearArt::Transparent) { 0.0 } else { 1.0 };
    let paint = Paint::glyph(Paint::solid(0, F2Dot14::from_f32(alpha)), shape);
    colr.base_glyph_list = Some(BaseGlyphList::new(1, vec![BaseGlyphPaint::new(dash, paint)])).into();
    if matches!(art, ClearArt::Clipped) {
        let clip = ClipBox::format_1(FWord::new(-900), FWord::new(-900), FWord::new(-800), FWord::new(-800));
        colr.clip_list = Some(ClipList::new(1, 1, vec![Clip::new(dash, dash, clip)])).into();
    }
    colr_font_with(family, &colr)
}

/// The bundled Source Sans 3 Regular as `family` with `colr` and [`colr_font`]'s palette.
pub fn colr_font_with(family: &str, colr: &write_fonts::tables::colr::Colr) -> Option<Vec<u8>> {
    with_colr(SOURCE_SANS, family_names(family, &[])?, colr)
}

/// The family of [`colr_variable_font`].
pub const COLR_VARIABLE_FAMILY: &str = "Colrtest Variable";

/// [`variable_font`] as family [`COLR_VARIABLE_FAMILY`], with a `COLR` (v0) table in which
/// [`COLOUR_CHAR`] is the outline of `l` (one of [`VARIABLE_CHARS`]) in red, so its layer widens
/// with the weight. `None` when it can't be built.
pub fn colr_variable_font() -> Option<Vec<u8>> {
    use write_fonts::tables::colr::{BaseGlyph, Colr, Layer};
    use write_fonts::types::GlyphId16;
    let [base, l] = source_sans_gids([COLOUR_CHAR, 'l'])?;
    let colr = Colr::new(1, Some(vec![BaseGlyph::new(GlyphId16::new(base), 0, 1)]), Some(vec![Layer::new(GlyphId16::new(l), 0)]), 1);
    let axis_names = [(256, "Weight"), (257, "Normal"), (258, "SemiBold"), (259, "Bold")];
    with_colr(&variable_font()?, family_names(COLR_VARIABLE_FAMILY, &axis_names)?, &colr)
}

/// [`variable_font`] (one weight axis, 400 to 700) as `family` with `colr` and [`colr_font`]'s
/// palette. `None` when it can't be built.
pub fn colr_variable_font_with(family: &str, colr: &write_fonts::tables::colr::Colr) -> Option<Vec<u8>> {
    with_colr(&variable_font()?, family_names(family, &[])?, colr)
}

/// A `name` table for Regular of `family`, with `more` records.
fn family_names(family: &str, more: &[(u16, &str)]) -> Option<Vec<u8>> {
    let ps = family.replace(' ', "");
    let (full, postscript) = (format!("{family} Regular"), format!("{ps}-Regular"));
    let mut records = vec![(1, family), (2, "Regular"), (4, full.as_str()), (6, postscript.as_str())];
    records.extend_from_slice(more);
    name_table(&records)
}

/// Font `base` with the `name` table `name`, `colr` and [`colr_font`]'s palette.
fn with_colr(base: &[u8], name: Vec<u8>, colr: &write_fonts::tables::colr::Colr) -> Option<Vec<u8>> {
    use write_fonts::tables::cpal::{ColorRecord, Cpal};
    let font = skrifa::FontRef::new(base).ok()?;
    let records = [COLR_RED, COLR_BLUE, COLR_GREEN].map(|[r, g, b, a]| ColorRecord::new(b, g, r, a)).to_vec();
    let cpal = Cpal::new(3, 1, 3, Some(records), vec![0]);
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_table(colr).ok()?;
    builder.add_table(&cpal).ok()?;
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}

/// The character whose glyph [`svg_font`]'s first document draws.
pub const SVG_CHAR: char = 'E';

/// The glyph id of `ch` in the bundled Source Sans 3 (and the fonts made from it).
pub fn source_sans_gid(ch: char) -> Option<u16> {
    source_sans_gids([ch]).map(|[g]| g)
}

/// The bundled Source Sans 3 Regular as `family` with an `SVG ` table written from the OpenType
/// specification: `documents` are (first glyph, last glyph, SVG document), in glyph order. Its
/// outlines stay. `None` when it can't be built.
pub fn svg_font(family: &str, documents: &[(u16, u16, &str)]) -> Option<Vec<u8>> {
    let font = skrifa::FontRef::new(SOURCE_SANS).ok()?;
    let ps = family.replace(' ', "");
    let name = name_table(&[(1, family), (2, "Regular"), (4, &format!("{family} Regular")), (6, &format!("{ps}-Regular"))])?;
    // The header (version, the document list's offset, reserved), then the document list: its
    // records (first and last glyph, the document's offset from the list and length), then the
    // documents.
    let records = documents.len();
    let mut list = (u16::try_from(records).ok()?).to_be_bytes().to_vec();
    let mut offset = 2 + 12 * records;
    for (first, last, doc) in documents {
        list.extend(first.to_be_bytes());
        list.extend(last.to_be_bytes());
        list.extend((u32::try_from(offset).ok()?).to_be_bytes());
        list.extend((u32::try_from(doc.len()).ok()?).to_be_bytes());
        offset += doc.len();
    }
    for (_, _, doc) in documents {
        list.extend(doc.as_bytes());
    }
    let mut svg = vec![0, 0, 0, 0, 0, 10, 0, 0, 0, 0];
    svg.extend(list);
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name);
    builder.add_raw(Tag::new(b"SVG "), svg);
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag())?.as_bytes());
        }
    }
    Some(builder.build())
}
