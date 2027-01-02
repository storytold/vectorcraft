//! Transfer functions: the procedures `settransfer` and `setcolortransfer` set, which change the
//! amount of each color component on its way to the device (PLRM 3rd ed., §7.3). Programs set them to
//! tint a gray image or to correct the tones of an image, and some pages have them for all of their art,
//! for one press or to print as a negative. An image's samples go through them. Other art has the
//! colors the file sets for it.

use std::cell::Cell;

use craft_geom::shapes::convex_hull;
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean_checked};
use vectorcraft_color::cms::PROCESS_PLATES;
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_effects::preview::encloses_area;

use super::paint::{Painted, Part, fill_reaches, polygon};
use super::state::sane;
use super::{BezPath, FillRule, HashMap, Interp, Live, Obj, Op, PathData, Point, PsError, Rc, Rect, Res, Shape, Space, ps_err};

/// The warning for an image whose transfer functions fail, or take too long.
pub(crate) const TRANSFER_UNREAD: &str = "images whose transfer functions couldn't be read came in without them";
/// Most elements of a path that [`Interp::covers_area`] and [`Interp::cut`] measure, enough for the hull of a patch. A
/// clip is measured again for each art in it.
const MAX_MEASURED: usize = 20;

/// The transfer functions a program set.
#[derive(Debug)]
pub(crate) struct Transfer {
    /// Those of red, green, blue and gray, which cyan, magenta, yellow and black share. Each takes and
    /// gives an amount of light from 0 to 1, for an ink too: 0 is all of the ink.
    functions: [Obj; 4],
    /// Whether the first art they painted is an image. `None` until they paint any art.
    image_first: Cell<Option<bool>>,
    _live: Live,
}

impl Transfer {
    /// `functions`, in the order of [`Self::functions`].
    fn new(functions: [Obj; 4]) -> Self {
        Self { functions, image_first: Cell::new(None), _live: Live::new(std::mem::size_of::<Self>()) }
    }

    /// Is one of them a procedure that does anything?
    fn has_work(&self) -> bool {
        self.functions.iter().any(|f| matches!(f, Obj::Array { items, .. } if items.len() > 0))
    }

    /// Are they for images: does one of them do anything, and did they paint no art yet, or an image first?
    /// Functions that painted other art first are those of the page, and an image keeps its colors under them
    /// as the art around it does.
    fn for_images(&self) -> bool {
        self.image_first.get().unwrap_or(true) && self.has_work()
    }
}

/// The transfer functions an image is painted with, and what they give for the values its samples have,
/// by the function and the value's bits.
pub(crate) struct Tones {
    transfer: Rc<Transfer>,
    given: HashMap<(usize, u64), f64>,
}

impl Tones {
    /// Are its functions for images still ([`Transfer::for_images`])? The procedures an image reads its data
    /// from can paint other art before the image paints.
    pub(crate) fn for_images(&self) -> bool {
        self.transfer.for_images()
    }
}

/// Where some art paints (document space). The clips can leave less of it.
#[derive(Clone, Copy)]
pub(crate) enum Shown<'a> {
    /// Somewhere within these bounds.
    Within(Rect),
    /// Where filling this path by this rule paints.
    Fill(&'a BezPath, FillRule),
}

impl Shown<'_> {
    fn bounds(self) -> Rect {
        match self {
            Self::Within(bounds) => bounds,
            Self::Fill(path, _) => path.bounding_box(),
        }
    }
}

/// The part of the page that some paths leave together (document space).
struct Seen {
    /// What their bounds leave.
    area: Rect,
    /// What the paths whose outlines go through `area` have in common, and the rule that fills it. `None` while all
    /// of `area` is left.
    common: Option<(BezPath, FillRule)>,
}

/// Which of [`Transfer::functions`] component `i` of a color in `space` goes through, and whether the
/// component is an amount of ink. `None` for a spot ink: only a halftone dictionary has functions for
/// those (PLRM 3rd ed., §7.3).
fn function_of(space: &Space, i: usize) -> Option<(usize, bool)> {
    match space {
        // On a device that prints in CMYK too, a gray goes through the function of black alone.
        Space::Gray => Some((3, false)),
        Space::Rgb => Some((i, false)),
        Space::Cmyk => Some((i, true)),
        Space::Inks { names, .. } => {
            let name = names.get(i)?;
            PROCESS_PLATES.iter().position(|plate| **plate == **name).map(|plate| (plate, true))
        }
        Space::Indexed { .. } | Space::Pattern(_) => None,
    }
}

/// The sixteen control points of each patch of `mesh` as a bicubic surface, whose hull holds all that the patch
/// paints. It can paint past the hull of its edges, and past an outline that folds over.
fn control_points(mesh: &GradientMesh) -> Vec<Point> {
    let mut points = vec![];
    for r in 0..mesh.rows as usize {
        for c in 0..mesh.cols as usize {
            let [top, bottom, left, right] = [mesh.edge_u(r, c), mesh.edge_u(r + 1, c), mesh.edge_v(r, c), mesh.edge_v(r, c + 1)]
                .map(|edge| [edge.p0, edge.p1, edge.p2, edge.p3].map(Point::to_vec2));
            // As [`GradientMesh::eval`] adds the edges up, with its linear parts raised to cubic ones.
            points.extend((0..16).map(|i| {
                let (row, col) = (i / 4, i % 4);
                let (v, u) = (row as f64 / 3.0, col as f64 / 3.0);
                let corners = (top[0] * (1.0 - u) + top[3] * u) * (1.0 - v) + (bottom[0] * (1.0 - u) + bottom[3] * u) * v;
                (top[col] * (1.0 - v) + bottom[col] * v + left[row] * (1.0 - u) + right[row] * u - corners).to_point()
            }));
        }
    }
    points
}

/// What the fills of `a` and `b`, each with its rule, have in common, as a path for the nonzero rule, and how much of
/// `area` it covers. `None` when that can't be worked out or takes more than `budget`, which goes down by what it takes.
fn common_part(a: (&BezPath, FillRule), b: (&BezPath, FillRule), area: Rect, budget: &mut u64) -> Option<(BezPath, Part)> {
    let mut pay = |work: usize| {
        *budget = budget.checked_sub(work as u64)?;
        Some(())
    };
    // Each edge can be compared with all the others.
    let edges = a.0.elements().len() + b.0.elements().len();
    pay(edges * edges)?;
    let (left, right) = (PathData::from_bezpath(a.0), PathData::from_bezpath(b.0));
    let common = try_boolean_checked(&left, a.1, &right, b.1, BoolOp::Intersect, DEFAULT_PRECISION).ok()?.to_bezpath();
    let edges = common.elements().len();
    pay(edges * edges)?;
    if !encloses_area(&common, FillRule::NonZero) {
        return Some((common, Part::Nothing));
    }
    let part = fill_reaches(&common, FillRule::NonZero, area, || pay(1).ok_or(PsError::Limit("the common area takes too long"))).ok()?;
    Some((common, part))
}

impl Interp<'_> {
    /// Are transfer functions in force that do anything and painted no art yet? On the null device they
    /// paint none.
    pub(crate) fn awaits_first_art(&self) -> bool {
        !self.g.null && self.g.transfer.as_ref().is_some_and(|transfer| transfer.image_first.get().is_none() && transfer.has_work())
    }

    /// Note that an image is painted where it is `shown`, for [`Transfer::for_images`].
    pub(crate) fn note_image(&mut self, shown: Shown<'_>) -> Res {
        self.note_painted(true, shown, None, |_, _| Ok(true))
    }

    /// Note that art other than an image is painted where it is `shown`.
    pub(crate) fn note_art(&mut self, shown: Shown<'_>) -> Res {
        self.note_painted(false, shown, None, |_, _| Ok(true))
    }

    /// [`Self::note_art`] for art in a gradient: one that stops at an end paints only `painted`, and another one
    /// all of the art.
    pub(super) fn note_gradient(&mut self, shown: Shown<'_>, painted: Option<&Painted>) -> Res {
        self.note_painted(false, shown, None, |it, seen| {
            let Some(painted) = painted else { return Ok(true) };
            // It was compared with the bounds before the outlines left less of them.
            if seen.common.is_some() {
                return Ok(it.cut(seen, &painted.path, painted.rule)?.is_some());
            }
            it.spend(painted.work())?;
            Ok(painted.part_of(seen.area) != Part::Nothing)
        })
    }

    /// [`Self::note_art`] for `meshes`, which the image mask they paint, if any, shows only where `mask` is. They are
    /// art only where the hull of the [`control_points`] of one of them shows: the bounds of them all hold more.
    pub(crate) fn note_meshes(&mut self, meshes: &[GradientMesh], mask: Option<Shown<'_>>) -> Res {
        if !self.awaits_first_art() {
            return Ok(());
        }
        // Each patch has sixteen control points.
        self.spend(meshes.iter().map(|mesh| 16 * u64::from(mesh.rows) * u64::from(mesh.cols)).sum())?;
        let patches: Vec<Vec<Point>> = meshes.iter().map(control_points).collect();
        let finite = patches.iter().flatten().filter(|p| p.is_finite());
        let Some(bounds) = finite.map(|p| Rect::from_points(*p, *p)).reduce(|a, b| a.union(b)) else { return Ok(()) };
        let shown = mask.unwrap_or(Shown::Within(bounds));
        // Too far away to measure: where lengths overflow, a hull loses corners and cutting its edges may not end.
        if !sane(bounds) {
            return self.note_painted(false, shown, Some(bounds), |_, _| Ok(true));
        }
        // The patches before this one paint none of what the bounds leave, so none of what the outlines leave either.
        let mut first = 0;
        self.note_painted(false, shown, Some(bounds), |it, seen| {
            for (i, points) in patches.iter().enumerate().skip(first) {
                let corners = convex_hull(points.clone());
                // Points on one line have no area between them.
                if corners.len() < 3 {
                    continue;
                }
                let hull = polygon(&corners);
                if it.cut(seen, &hull, FillRule::NonZero)?.is_some() && it.covers_area(&hull, FillRule::NonZero)? {
                    first = i;
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// Note that the whole page is painted, as `erasepage` does whatever the clip is.
    pub(super) fn note_erased_page(&self) {
        if self.awaits_first_art() {
            self.note_first(false);
        }
    }

    /// Note that an `image` or other art is painted where it is `shown`, and only within `reach` when there is one.
    /// Art that paints none of what the clips leave together is not noted. `paints` tells whether the art paints any of
    /// the part that they and `shown` leave. It is asked first for what their bounds leave, and again when their outlines
    /// leave less.
    fn note_painted(&mut self, image: bool, shown: Shown<'_>, reach: Option<Rect>, mut paints: impl FnMut(&mut Self, &Seen) -> Res<bool>) -> Res {
        if !self.awaits_first_art() {
            return Ok(());
        }
        let bounds = shown.bounds();
        let mut area = reach.map_or(bounds, |reach| bounds.intersect(reach));
        if area.is_zero_area() {
            return Ok(());
        }
        let clips = self.g.clips.clone();
        let regions = || clips.iter().filter_map(|clip| clip.region.as_ref());
        for (path, _) in regions() {
            self.spend_elements(path.elements().len())?;
            area = area.intersect(path.bounding_box());
        }
        let mut seen = Seen { area, common: None };
        if area.is_zero_area() || !paints(self, &seen)? {
            return Ok(());
        }
        if let Shown::Fill(path, rule) = shown {
            let Some(left) = self.cut(&seen, path, rule)? else { return Ok(()) };
            seen = left;
        }
        for (path, rule) in regions() {
            if !self.covers_area(path, *rule)? {
                return Ok(());
            }
            let Some(left) = self.cut(&seen, path, *rule)? else { return Ok(()) };
            seen = left;
        }
        if seen.common.is_none() || paints(self, &seen)? {
            self.note_first(image);
        }
        Ok(())
    }

    /// What the fill of `path` by `rule` covers of `seen`, or `None` when it covers none of it. A path that is too far
    /// away or has more than [`MAX_MEASURED`] elements leaves all of `seen` when its outline goes through the area, and
    /// so does one whose common area with the paths before it can't be worked out.
    fn cut(&mut self, seen: &Seen, path: &BezPath, rule: FillRule) -> Res<Option<Seen>> {
        let leaves = |common: Option<(BezPath, FillRule)>| Ok(Some(Seen { area: seen.area, common }));
        let elements = path.elements().len();
        match self.part_filled(path, rule, seen.area)? {
            Part::Nothing => return Ok(None),
            Part::Some if elements <= MAX_MEASURED => {}
            Part::Some | Part::Whole => return leaves(seen.common.clone()),
        }
        let Some((before, before_rule)) = &seen.common else { return leaves(Some((path.clone(), rule))) };
        match common_part((before, *before_rule), (path, rule), seen.area, &mut self.out.cut_budget) {
            Some((_, Part::Nothing)) => Ok(None),
            Some((common, _)) => leaves(Some((common, FillRule::NonZero))),
            None => leaves(seen.common.clone()),
        }
    }

    /// How much of `area` the fill of `path` by `rule` covers: some of it when its outline goes through `area`. A path
    /// too far away to measure counts as one that covers the whole. Each element of the path, and each piece of its
    /// outline that is looked at, counts as an operation.
    fn part_filled(&mut self, path: &BezPath, rule: FillRule, area: Rect) -> Res<Part> {
        if !sane(path.bounding_box()) {
            return Ok(Part::Whole);
        }
        self.spend_elements(path.elements().len())?;
        fill_reaches(path, rule, area, || self.spend(1))
    }

    /// Does the fill of `path` by `rule` cover any area ([`encloses_area`])? That of a straight line covers none. A
    /// path of more than [`MAX_MEASURED`] elements counts as one that does.
    pub(super) fn covers_area(&mut self, path: &BezPath, rule: FillRule) -> Res<bool> {
        let elements = path.elements().len();
        if elements > MAX_MEASURED {
            return Ok(true);
        }
        // Each of its edges can be compared with all the others.
        self.spend_elements(elements * elements)?;
        Ok(encloses_area(path, rule))
    }

    /// Note whether the first art that the functions in force paint is an `image`.
    fn note_first(&self, image: bool) {
        if let Some(transfer) = &self.g.transfer {
            transfer.image_first.set(Some(image));
        }
    }

    /// `settransfer`, or `setcolortransfer` when `op` is that.
    pub(super) fn set_transfer(&mut self, op: Op) -> Res {
        let functions = if op == Op::SetColorTransfer {
            let [gray, blue, green, red] = [self.pop()?, self.pop()?, self.pop()?, self.pop()?];
            [red, green, blue, gray]
        } else {
            let all = self.pop()?;
            [all.clone(), all.clone(), all.clone(), all]
        };
        if functions.iter().any(|f| !matches!(f, Obj::Array { exec: true, .. })) {
            return ps_err("typecheck", op.name());
        }
        self.g.transfer = Some(Rc::new(Transfer::new(functions)));
        Ok(())
    }

    /// `currentcolortransfer`, or `currenttransfer`, which gives the function of gray, when `op` is that.
    pub(super) fn push_transfer(&mut self, op: Op) -> Res {
        let functions = match &self.g.transfer {
            Some(transfer) => transfer.functions.clone(),
            None => std::array::from_fn(|_| Obj::proc(vec![])),
        };
        let first = if op == Op::CurrentTransfer { 3 } else { 0 };
        functions.into_iter().skip(first).try_for_each(|f| self.push(f))
    }

    /// The transfer functions for an image that is read now, when there are any for images. Its data isn't read
    /// yet: [`Tones::for_images`] says whether they still are once it is. [`Self::note_image`] notes the image
    /// once it paints.
    pub(crate) fn image_tones(&self) -> Option<Tones> {
        let transfer = self.g.transfer.as_ref().filter(|transfer| !self.g.null && transfer.for_images())?;
        Some(Tones { transfer: transfer.clone(), given: HashMap::new() })
    }

    /// Put the components `comps` of an image's color in `space` through the functions of `tones`.
    pub(crate) fn tone(&mut self, tones: &mut Tones, space: &Space, comps: &mut [f64]) {
        for (i, v) in comps.iter_mut().enumerate() {
            let Some((function, ink)) = function_of(space, i) else { continue };
            let light = |v: f64| if ink { 1.0 - v } else { v };
            *v = light(self.transferred(tones, function, light(v.clamp(0.0, 1.0))));
        }
    }

    /// What function number `function` of `tones` gives for `value`. One that fails leaves the value as it
    /// is, with a warning. A function can be called at any time and depends on nothing but its operand (PLRM
    /// 3rd ed., §7.3), so it runs once for each value, and what else it does isn't kept.
    fn transferred(&mut self, tones: &mut Tones, function: usize, value: f64) -> f64 {
        let key = (function, value.to_bits());
        if let Some(given) = tones.given.get(&key) {
            return *given;
        }
        let procedure = tones.transfer.functions.get(function).cloned();
        let mut spare = self.out.transfer_budget;
        let given = procedure.and_then(|procedure| {
            self.on_spare(&mut spare, |it| {
                it.stack.clear();
                it.push_num(value)?;
                it.call(procedure)?;
                it.pop_num()
            })
        });
        self.out.transfer_budget = spare;
        if given.is_none() {
            self.out.warn(TRANSFER_UNREAD);
        }
        let given = given.map_or(value, |v| v.clamp(0.0, 1.0));
        tones.given.insert(key, given);
        given
    }
}
