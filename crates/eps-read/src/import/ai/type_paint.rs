//! The paints type takes from the art styles its characters name.
//!
//! A run of characters names an art style of one paint for its fill or stroke (key 5 of the paint
//! in the text document, `ate`). The document keeps a copy of that paint in each run, so a file of
//! many runs that name one gradient with many stops asks for the product of the two. The runs read
//! from the file share one [`TypePaint`]; a gradient is read from its definition only for a run that
//! names it; and the copies of all the runs of a file are held to [`MAX_TYPE_PAINT`] bytes.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use kurbo::Affine;
use vectorcraft_color::gradient::{Gradient, GradientPaint, GradientStop};
use vectorcraft_color::{Color, Paint};

use super::paint::{Instance, Named, ShownNames};
use crate::ai_ops::keep_read_flat;
use crate::import::ate::pattern_places;

/// The most bytes the paints that art styles give the characters of one file take, each run's copy
/// counted ([`copy_size`]).
pub(crate) const MAX_TYPE_PAINT: usize = 1 << 26;

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// The limit in place of [`MAX_TYPE_PAINT`] ([`with_type_paint_limit`]).
    static TEST_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The bytes of a file's room for the paints of its type: [`MAX_TYPE_PAINT`], or a test's limit.
pub fn type_paint_limit() -> usize {
    #[cfg(any(test, feature = "work-count"))]
    if let Some(limit) = TEST_LIMIT.get() {
        return limit;
    }
    MAX_TYPE_PAINT
}

/// `f` run with `limit` in place of [`MAX_TYPE_PAINT`].
#[cfg(any(test, feature = "work-count"))]
pub fn with_type_paint_limit<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    TEST_LIMIT.set(Some(limit));
    let out = f();
    TEST_LIMIT.set(None);
    out
}

/// The warning when [`MAX_TYPE_PAINT`] leaves paints out.
pub const TYPE_PAINTS_LEFT_OUT: &str =
    "gradients, patterns and swatch links of type past VectorCraft's limits were left out: that type came in with plain colors";

/// The names that colors took because a swatch has theirs (`Reader::file_swatches`).
#[derive(Debug, Default)]
pub(super) struct NewNames {
    /// The new name of each.
    pub(super) renamed: HashMap<String, String>,
    /// The process colors that keep a name whose spot ink took a new one.
    pub(super) process: HashMap<String, OneOfTwo>,
    /// The colors that share their name in the file with a color of the other kind, by that name.
    pub(super) apart: HashMap<String, Apart>,
}

/// A color of the file as art shows its tints.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tints {
    pub(super) color: Color,
    /// The RGB color that its tints below 100% are mixed from, if they aren't tints of `color`.
    pub(super) rgb: Option<Color>,
}

impl Tints {
    /// The colors that art in this one can have at `tint`.
    fn at(&self, tint: f32) -> impl Iterator<Item = Color> {
        let mixed = self.rgb.filter(|_| tint < 1.0);
        [Some(self.color), mixed].into_iter().flatten().map(move |c| c.tinted(tint))
    }

    /// Is `color` this one at `tint`? Every color is alike at no tint.
    fn is(&self, color: &Color, tint: f32) -> bool {
        tint > 0.0 && self.at(tint).any(|c| c == *color)
    }
}

/// One of the two colors of a file that defines a name both as a spot ink and as a global process color.
#[derive(Debug)]
pub(super) struct OneOfTwo {
    pub(super) own: Tints,
    /// The other color of the name.
    pub(super) other: Tints,
}

impl OneOfTwo {
    /// Is `color` at `tint` this one and not the other? It is neither where the two look alike at that tint.
    fn is(&self, color: &Color, tint: f32) -> bool {
        self.own.is(color, tint) && !self.other.is(color, tint)
    }

    /// Does art in the two look alike at some tint because their colors, or those of their tints, match?
    pub(super) fn alike(&self) -> bool {
        let colors = |t: Tints| [Some(t.color), t.rgb];
        colors(self.own).iter().flatten().any(|c| colors(self.other).contains(&Some(*c)))
    }

    /// Does `n`, a use of a color with the name, have this one's full color and a tint that shows the other one alike?
    /// Two colors that differ can round to the same one at a low tint. A tint that shows nothing of `n` isn't one
    /// ([`Named::is_blank`]).
    pub(super) fn is_alike_in(&self, n: &Named) -> bool {
        n.color == self.own.color && !n.is_blank() && self.own.at(n.tint).any(|c| self.other.is(&c, n.tint))
    }
}

/// The one of the two colors of a name that the swatch of the name isn't, which has a swatch of its own.
#[derive(Debug)]
pub(super) struct Apart {
    pub(super) color: OneOfTwo,
    /// Is it the spot ink?
    pub(super) spot: bool,
    /// The name of its swatch.
    pub(super) name: String,
}

impl NewNames {
    /// Does no color have a new name?
    pub(super) fn is_empty(&self) -> bool {
        self.renamed.is_empty() && self.apart.is_empty()
    }

    /// Gives `link`, of an object in `color` at `tint` of the swatch, its new name. Whether it has one.
    pub(super) fn follow(&self, color: &Color, link: &mut Option<String>, tint: f32) -> bool {
        let Some(new) = link.as_ref().and_then(|l| self.of(l, color, tint)) else { return false };
        *link = Some(new.clone());
        true
    }

    /// The name that a link to `name` takes, of an object in `color` at `tint` of the swatch, if it changes.
    /// An object that either color of the name can be at that tint is linked to the swatch of the name.
    pub(super) fn of(&self, name: &str, color: &Color, tint: f32) -> Option<&String> {
        if let Some(apart) = self.apart.get(name).filter(|a| a.color.is(color, tint)) {
            return Some(&apart.name);
        }
        let keeps = self.process.get(name).is_some_and(|process| process.is(color, tint));
        self.renamed.get(name).filter(|_| !keeps)
    }
}

/// The state of a file's room for the paints of its type at one time ([`TypePaint::paint_room`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaintRoom {
    /// The bytes left.
    left: usize,
    /// A run had gone without its paint for want of room.
    left_out: bool,
}

/// What the art styles that paint a file's type are read with, and the room left for their copies.
#[derive(Debug)]
pub(crate) struct FilePaints {
    gradients: HashMap<String, Gradient>,
    shown: ShownNames,
    /// The new names of the swatches that took a free name, by the names the file has.
    new_names: NewNames,
    /// Where art space goes in the space the paints are kept in, which is art space itself: each run
    /// takes its copy from there to its type ([`TypePaint::copy`]).
    to_doc: Affine,
    /// The bytes that are left of the limit.
    room: AtomicUsize,
    /// A run went without its paint for want of room.
    left_out: AtomicBool,
}

impl FilePaints {
    /// The gradients a file defines, with the names they are shown by, the swatches renamed on
    /// import, and the map of art space to the space the paints are kept in.
    pub(super) fn new(gradients: HashMap<String, Gradient>, shown: ShownNames, new_names: NewNames, to_doc: Affine) -> Self {
        Self { gradients, shown, new_names, to_doc, room: type_paint_limit().into(), left_out: false.into() }
    }

    /// Gives back `size` bytes that [`Self::take`] spent.
    fn give_back(&self, size: usize) {
        self.room.fetch_add(size, Relaxed);
    }

    /// What `f` makes, with the copies of the paints it takes not counted once it returns: `f` makes type
    /// that is measured and dropped. The copies of `f` are held to the room that is left.
    fn measured<T>(&self, f: impl FnOnce() -> T) -> T {
        let before = self.paint_room();
        let out = f();
        self.set_paint_room(before);
        out
    }

    /// What is left of the room, and whether a run went without its paint.
    fn paint_room(&self) -> PaintRoom {
        PaintRoom { left: self.room.load(Relaxed), left_out: self.left_out.load(Relaxed) }
    }

    /// Puts the room back to `room`, which [`Self::paint_room`] gave before type that is dropped was made.
    fn set_paint_room(&self, room: PaintRoom) {
        self.room.store(room.left, Relaxed);
        self.left_out.store(room.left_out, Relaxed);
    }

    /// Spends `size` bytes of the room, when that many are left. Whether they were.
    fn take(&self, size: usize) -> bool {
        let taken = self.room.try_update(Relaxed, Relaxed, |left| left.checked_sub(size)).is_ok();
        if !taken {
            self.left_out.store(true, Relaxed);
        }
        taken
    }
}

/// The paint an art style of one paint gives the characters that name it.
#[derive(Debug)]
pub struct TypePaint {
    kind: Kind,
    file: Arc<FilePaints>,
    /// The size of a copy ([`copy_size`]), `None` when the style paints nothing type can take. It is
    /// found the first time a run asks for a copy or a named style for [`Self::is_placed`].
    size: OnceLock<Option<usize>>,
}

#[derive(Debug)]
enum Kind {
    /// A pattern placed in art space, or a color linked to its swatch.
    Read(Paint),
    /// A gradient, still to be read from its definition.
    Gradient(Box<Instance>),
}

impl TypePaint {
    /// A pattern placed in art space, or a color linked to its swatch.
    pub(super) fn read(paint: Paint, file: &Arc<FilePaints>) -> Arc<Self> {
        Arc::new(Self { kind: Kind::Read(paint), file: file.clone(), size: OnceLock::new() })
    }

    /// The gradient that `instance` places.
    pub(super) fn gradient(instance: Instance, file: &Arc<FilePaints>) -> Arc<Self> {
        Arc::new(Self { kind: Kind::Gradient(Box::new(instance)), file: file.clone(), size: OnceLock::new() })
    }

    /// Is it a gradient? The later frames of a thread, which hold no text, take none.
    pub(crate) fn is_gradient(&self) -> bool {
        matches!(self.kind, Kind::Gradient(_) | Kind::Read(Paint::Gradient(_)))
    }

    /// The name of its pattern, when it is one.
    pub(crate) fn pattern(&self) -> Option<&str> {
        match &self.kind {
            Kind::Read(Paint::Pattern { pattern, .. }) => Some(pattern),
            _ => None,
        }
    }

    /// The size of a run's copy ([`copy_size`]), `None` when the style gives type no paint.
    fn size(&self) -> Option<usize> {
        *self.size.get_or_init(|| self.in_art().and_then(|p| copy_size(&p)))
    }

    /// Is it a pattern or gradient that has a place on a page that art space goes onto by `to_page`?
    /// A named character style, which has no place of its own, can't hold one.
    pub(crate) fn is_placed(&self, to_page: Affine) -> bool {
        match &self.kind {
            Kind::Read(Paint::Pattern { xf, .. }) => pattern_places(&keep_read_flat(*xf, to_page * *xf)),
            _ => self.is_gradient() && self.size().is_some(),
        }
    }

    /// What `f` makes, its copies of the file's paints not counted once it returns
    /// ([`FilePaints::measured`]).
    pub(crate) fn measured<T>(&self, f: impl FnOnce() -> T) -> T {
        self.file.measured(f)
    }

    /// The room that the file's paints have now.
    pub(crate) fn paint_room(&self) -> PaintRoom {
        self.file.paint_room()
    }

    /// Puts the file's room back to `room`, where the type made since is dropped.
    pub(crate) fn set_paint_room(&self, room: PaintRoom) {
        self.file.set_paint_room(room);
    }

    /// Has a run of the file gone without its paint for want of room ([`MAX_TYPE_PAINT`])?
    pub(crate) fn left_out(&self) -> bool {
        self.file.left_out.load(Relaxed)
    }

    /// The paint in art space, a gradient's stops linked as those of the objects' gradients are.
    /// `None` for a gradient the file doesn't define or that has no extent.
    fn in_art(&self) -> Option<Cow<'_, Paint>> {
        let instance = match &self.kind {
            Kind::Read(paint) => return Some(Cow::Borrowed(paint)),
            Kind::Gradient(instance) => instance,
        };
        let mut paint = instance.paint(&self.file.gradients, &self.file.shown, self.file.to_doc)?;
        paint.map_links(&mut |color, link, tint| self.file.new_names.follow(color, link, *tint));
        Some(Cow::Owned(paint))
    }

    /// A run's own copy of the paint, a pattern or gradient taken into the type's text space by
    /// `to_text`, charged to the file's room. `None` when the style gives no paint, when it can't be
    /// placed there (a text space out of range, or a pattern whose matrix is nearly flat at the type's
    /// size on the page), which takes no room, and past the room: the run keeps its color. A pattern
    /// whose matrix is flat is kept, and paints nothing.
    pub(crate) fn copy(&self, to_text: Affine) -> Option<Paint> {
        let size = self.size()?;
        if !self.file.take(size) {
            return None;
        }
        let copy = self.placed_by(to_text);
        if copy.is_none() {
            self.file.give_back(size);
        }
        copy
    }

    /// The paint, a pattern or gradient taken into the type's text space by `to_text`, or `None` when
    /// it can't be placed there.
    fn placed_by(&self, to_text: Affine) -> Option<Paint> {
        let mut paint = self.in_art()?.into_owned();
        let placed = match &mut paint {
            Paint::Pattern { xf, .. } => {
                *xf = keep_read_flat(*xf, to_text * *xf);
                pattern_places(xf)
            }
            Paint::Gradient(g) => {
                // One already in the type's space keeps its place to the last digit.
                if to_text != Affine::IDENTITY {
                    g.transform(to_text);
                }
                g.geom.is_some_and(|p| p.start.is_finite() && p.end.is_finite() && p.aspect.is_finite() && p.focal.is_none_or(|f| f.is_finite()))
            }
            _ => true,
        };
        placed.then_some(paint)
    }

    /// `paint` as the one paint of a file with `room` bytes left for copies.
    #[cfg(test)]
    pub(crate) fn of(paint: Paint, room: usize) -> Arc<Self> {
        let file = FilePaints::new(HashMap::new(), ShownNames::default(), NewNames::default(), Affine::IDENTITY);
        Self::read(paint, &Arc::new(FilePaints { room: room.into(), ..file }))
    }

    /// Has a run asked for a copy of the paint?
    #[cfg(test)]
    pub(crate) fn asked_for(&self) -> bool {
        self.size.get().is_some()
    }
}

/// The bytes a run's copy of `paint` takes besides the run itself: a gradient's settings and stops,
/// and the names it holds. `None` for a paint that a run doesn't take from a style (a color without a
/// swatch, which the run has itself).
fn copy_size(paint: &Paint) -> Option<usize> {
    match paint {
        Paint::Solid { swatch: Some(name), .. } | Paint::Pattern { pattern: name, .. } => Some(name.len()),
        Paint::Gradient(g) => Some(gradient_size(g)),
        Paint::Solid { swatch: None, .. } | Paint::None => None,
    }
}

/// The bytes of a copy of gradient `g`.
pub fn gradient_size(g: &GradientPaint) -> usize {
    let name = |n: &Option<String>| n.as_ref().map_or(0, String::len);
    let stops = g.gradient.stops.iter().fold(0usize, |sum, s| sum.saturating_add(size_of::<GradientStop>()).saturating_add(name(&s.swatch)));
    stops.saturating_add(size_of::<GradientPaint>()).saturating_add(name(&g.swatch))
}

#[cfg(test)]
mod tests {
    use super::super::obj::{Names, V};
    use super::*;
    use vectorcraft_color::gradient::GradientKind;

    /// A gradient "Ramp" of `stops` stops, the first linked to the swatch "Ink", in a file that
    /// renamed that swatch, with `room` bytes for copies.
    fn file(stops: u16, room: usize) -> Arc<FilePaints> {
        let mut list: Vec<GradientStop> =
            (0..stops).map(|i| GradientStop::new(f32::from(i) / f32::from(stops - 1), Color::gray(f32::from(i % 2)))).collect();
        list[0].swatch = Some("Ink".into());
        let defs = HashMap::from([("Ramp".to_string(), Gradient::new(GradientKind::Linear, list))]);
        let new_names = NewNames { renamed: HashMap::from([("Ink".to_string(), "Ink 2".to_string())]), ..NewNames::default() };
        Arc::new(FilePaints { room: room.into(), ..FilePaints::new(defs, ShownNames::default(), new_names, Affine::IDENTITY) })
    }

    /// Gradient `name` placed by a matrix 100 points long.
    fn placed(name: &str) -> Instance {
        let nums = |v: &[f64]| v.iter().map(|n| V::Num(*n)).collect::<Vec<V>>();
        let mut i = Instance::begin(&[]);
        let mut bg = vec![V::Num(1.0), V::Str(name.as_bytes().to_vec())];
        bg.extend(nums(&[0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        i.bg(&bg, &mut Names::default());
        i.xm(&nums(&[100.0, 0.0, 0.0, 100.0, 10.0, 20.0]));
        i
    }

    /// A style's gradient is read from its definition only once a run asks for it, whatever the
    /// number of styles: of a thousand styles of one gradient, the one that is named is read.
    #[test]
    fn a_gradient_no_run_names_is_not_read() {
        let file = file(256, MAX_TYPE_PAINT);
        let styles: Vec<Arc<TypePaint>> = (0..1000).map(|_| TypePaint::gradient(placed("Ramp"), &file)).collect();
        assert_eq!(styles.iter().filter(|s| s.asked_for()).count(), 0);
        let Some(Paint::Gradient(g)) = styles[7].copy(Affine::translate((5.0, 0.0))) else { panic!("not a gradient") };
        assert_eq!(g.gradient.stops.len(), 256);
        assert_eq!(g.gradient.stops[0].swatch.as_deref(), Some("Ink 2"));
        assert_eq!(g.geom.map(|p| p.start), Some((15.0, 20.0).into()));
        assert_eq!(styles.iter().filter(|s| s.asked_for()).count(), 1);
        assert_eq!(file.room.load(Relaxed), MAX_TYPE_PAINT - gradient_size(&g), "only that copy is charged");
    }

    /// The styles of a file share its room: past it a run gets no copy, which the file's paints say.
    /// A gradient that isn't defined takes none of it.
    #[test]
    fn copies_of_all_styles_are_held_to_the_file_s_room() {
        let Some(Paint::Gradient(one)) = TypePaint::gradient(placed("Ramp"), &file(256, MAX_TYPE_PAINT)).copy(Affine::IDENTITY) else {
            panic!("not a gradient")
        };
        let size = gradient_size(&one);
        assert!(size >= 256 * size_of::<GradientStop>(), "each stop counts: {size}");
        let file = file(256, 2 * size);
        let (first, second) = (TypePaint::gradient(placed("Ramp"), &file), TypePaint::gradient(placed("Ramp"), &file));
        assert_eq!(TypePaint::gradient(placed("Other"), &file).copy(Affine::IDENTITY), None);
        assert!(first.copy(Affine::IDENTITY).is_some());
        assert!(second.copy(Affine::IDENTITY).is_some());
        assert!(!first.left_out() && !second.left_out());
        assert_eq!(first.copy(Affine::IDENTITY), None);
        assert!(first.left_out() && second.left_out());
    }

    /// A gradient and a pattern that can't be placed in a text space out of range take none of the
    /// file's room: the next run, in a space they can be placed in, gets its copy.
    #[test]
    fn a_copy_that_cant_be_placed_takes_no_room() {
        let Some(Paint::Gradient(one)) = TypePaint::gradient(placed("Ramp"), &file(2, MAX_TYPE_PAINT)).copy(Affine::IDENTITY) else {
            panic!("not a gradient")
        };
        let dots = Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((10.0, 20.0)) };
        let out_of_range = Affine::translate((f64::NAN, 0.0));
        for style in [TypePaint::gradient(placed("Ramp"), &file(2, gradient_size(&one))), TypePaint::of(dots, "Dots".len())] {
            assert_eq!(style.copy(out_of_range), None);
            assert!(style.copy(Affine::IDENTITY).is_some(), "{style:?}");
            assert!(!style.left_out());
        }
    }

    /// A radial gradient a thousandth as high as wide keeps that shape in the type that names it, and
    /// a round one stays round.
    #[test]
    fn a_narrow_radial_gradient_keeps_its_shape_in_type() {
        let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let defs = HashMap::from([("Glow".to_string(), Gradient::new(GradientKind::Radial, stops))]);
        let file = Arc::new(FilePaints::new(defs, ShownNames::default(), NewNames::default(), Affine::IDENTITY));
        for (high, aspect) in [(1.0, 0.001), (1000.0, 1.0)] {
            let mut i = placed("Glow");
            i.xm(&[1000.0, 0.0, 0.0, high, 0.0, 0.0].map(V::Num));
            let Some(Paint::Gradient(g)) = TypePaint::gradient(i, &file).copy(Affine::IDENTITY) else { panic!("not a gradient") };
            let geom = g.geom.unwrap();
            assert!((geom.length() - 1000.0).abs() < 1e-6, "{geom:?}");
            assert!((geom.aspect - aspect).abs() < 1e-6, "{aspect}: {geom:?}");
        }
        // Circles flattened onto lines at many angles, which rounding leaves a little wide, all get a
        // hundredth of their length across.
        for k in 1..60 {
            let (y, x) = (f64::from(k) * 0.1).sin_cos();
            let mut i = Instance::begin(&[]);
            let mut bg = vec![V::Num(1.0), V::Str(b"Glow".to_vec())];
            bg.extend([0.0, 0.0, 0.0, 100.0, 0.7 * x, 0.7 * y, 0.3 * x, 0.3 * y, 0.0, 0.0].map(V::Num));
            i.bg(&bg, &mut Names::default());
            let Some(Paint::Gradient(g)) = TypePaint::gradient(i, &file).copy(Affine::IDENTITY) else { panic!("not a gradient") };
            assert_eq!(g.geom.unwrap().aspect.to_bits(), 0.01f64.to_bits(), "{k}: {g:?}");
        }
    }
}
