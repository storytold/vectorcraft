use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use craft_geom::{BezPath, CubicBez, Line, ParamCurve as _, Point, Shape as _, SubPath};
use vectorcraft_color::gradient::Ramp;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
use vectorcraft_doc::MeshInks;
use vectorcraft_doc::inks::{spot_color, swatch_ink};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::overprint::DiscardWhite;

use crate::spots::stops_need_color_mix;

use super::analysis::{container_carry, draws_image, finite, has_effects, has_outward_contour, masked, reach};
use super::reach::{CLOSE, ClipReach, meet, spend};
use super::replaced::{ClipArea, ReplacedArt};
use super::{
    Arc, BlendMode, Color, FillRule, Knockout, Node, NodeKind, Paint, PathData, Rect, blends_inks, cmyk_planes, composite, effects, node_path,
    planes_cmyk, po, shapes,
};
use crate::wraps::{is_wrap_object, shows_wrap_object, wraps_clip_region};

// ---------- the compositor ----------

/// What an arrangement shape stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// Solid fills and clipping paths in solid or gradient regions.
    Vector,
    /// A gradient or mesh: regions inside are rasterized at the gradient resolution.
    Gradient,
    /// The fills of a path with one linear or radial gradient fill ([`Builder::ramps`]): a region
    /// where it is the only art without a flat color gets a gradient of the composited colors,
    /// other regions are rasterized as a [`Kind::Gradient`]'s are.
    Ramp,
    /// Anything else that has no single colour (patterns, images, masks, raster effects).
    Other,
}

impl Kind {
    /// Whether the shape is a gradient or a mesh.
    pub(super) fn is_gradient(self) -> bool {
        matches!(self, Kind::Gradient | Kind::Ramp)
    }
}

/// A solid fill, or the one gradient fill of a [`Kind::Ramp`] shape, as the compositor uses it.
pub struct Fill {
    /// What it composites: its screen colour (twice), or in a CMYK document its two ink planes
    /// ([`cmyk_planes`]). A gradient fill composites its color at [`Composer::along`] instead.
    pub planes: [[f32; 3]; 2],
    opacity: f32,
    blend: BlendMode,
    pub paint: Paint,
    pub overprint: bool,
    /// The inks of a piece of a gradient mesh ([`super::FillLayer::mesh_inks`]).
    pub(super) mesh_inks: Option<Arc<MeshInks>>,
    /// Whether it leaves the inks below it that it has none of ([`Builder::overprints`]).
    leaves_inks: bool,
    /// A gradient fill's colors and opacity in each of [`Self::planes`], mixed as the renderer
    /// mixes them: its expanded stops turned into the plane, then mixed linearly.
    ramp: Option<Box<[Ramp; 2]>>,
    /// What it puts on the plates of a group that keeps its spot inks ([`Builder::spots`]), when it
    /// has a kept spot ink or Registration in it. Any other fill prints as it shows.
    plates: Option<Box<FillPlates>>,
}

/// What a [`Fill`] in a spot ink prints, plate by plate.
struct FillPlates {
    /// What its process inks alone composite as ([`planes_of`]): white under a solid spot tint.
    process: [[f32; 3]; 2],
    /// The same of a gradient fill, along it.
    process_ramp: Option<Box<[Ramp; 2]>>,
    /// Its spot inks, as places in [`SpotInks::names`].
    spots: Vec<(usize, Tint)>,
    /// The Registration in it.
    registration: Option<Registered>,
    /// Whether its colors are mixes of its inks: those of a gradient around the hue wheel are not.
    by_plate: bool,
}

/// What a [`Fill`] with Registration in it prints.
struct Registered {
    /// The amount of Registration, which every plate prints.
    tint: Tint,
    /// The most that it prints of any ink without Registration.
    beside: Tint,
}

/// How much of a spot ink a fill prints.
enum Tint {
    Flat(f32),
    /// A gradient fill's, along it.
    Along(Ramp),
}

impl Tint {
    fn at(&self, along: Option<f32>) -> f32 {
        match self {
            Tint::Flat(tint) => *tint,
            Tint::Along(ramp) => along.map_or(0.0, |t| ramp.at(t)[0]),
        }
    }
}

impl FillPlates {
    /// How much of spot ink `ink` it prints, at place `along` of a gradient fill. Between a stop in
    /// the ink and one in Registration, each gives its share of the ink.
    fn tint(&self, ink: usize, along: Option<f32>) -> f32 {
        let own = self.spots.iter().find(|(i, _)| *i == ink).map_or(0.0, |(_, tint)| tint.at(along));
        (own + self.registered(along)).min(1.0)
    }

    /// How much Registration it prints, at place `along` of a gradient fill.
    fn registered(&self, along: Option<f32>) -> f32 {
        self.registration.as_ref().map_or(0.0, |r| r.tint.at(along))
    }
}

/// The spot inks a flattened group keeps on plates of their own.
pub(super) struct SpotInks<'a> {
    /// The document whose swatches the art links to.
    pub(super) doc: &'a super::Document,
    /// The swatches of placed files, by the names their art links to.
    pub(super) placed: &'a BTreeMap<String, super::Swatch>,
    /// The spot inks that the output prints in process inks: they are not kept.
    pub(super) converted: &'a BTreeSet<String>,
    /// Whether the output converts every spot ink, so that only Registration is kept.
    pub(super) converts_all: bool,
    /// Whether an image of the group can hold spot plates.
    pub(super) images: bool,
    /// The swatches of the kept inks: those of the output's own spot plates
    /// ([`super::FlattenOptions::spot_plates`]), then the others found in the art.
    pub(super) names: Vec<String>,
    /// How many of [`Self::names`] are the output's own spot plates. Registration prints on each.
    pub(super) separated: usize,
    /// Whether conflicting placed swatches left out a spot plate.
    pub(super) conflicting_plates: bool,
}

impl SpotInks<'_> {
    /// The name that the swatch at place `ink` of [`Self::names`] has in the flattened document
    /// ([`crate::spots::output_name`]).
    fn output_name(&self, ink: usize) -> &str {
        crate::spots::output_name(self.doc, self.placed, &self.names[ink])
    }

    /// The places of the first two of the output's own spot plates that none of `inks` prints on: an ink
    /// of a placed file can print on the plate of one of the document's swatches. Registration has the
    /// same amount on all of them, and only an image can hold more than one.
    fn unprinted(&self, inks: &BTreeSet<usize>) -> Vec<usize> {
        let own: HashSet<&str> = inks.iter().map(|ink| self.output_name(*ink)).collect();
        (0..self.separated).filter(|ink| !own.contains(self.output_name(*ink))).take(2).collect()
    }

    /// The solid color of spot ink `name`, `None` when that is no spot ink.
    pub(super) fn color(&self, name: &str) -> Option<Color> {
        match self.placed.get(name) {
            Some(w) => swatch_ink(w).map(|c| self.doc.linked_color(c, true)),
            None => spot_color(self.doc, name),
        }
    }

    /// The place in [`Self::names`] of the ink of swatch `name`, `None` when it is no kept spot ink.
    fn index(&mut self, name: &str) -> Option<usize> {
        if self.converts_all {
            return None;
        }
        if let Some(i) = self.names.iter().position(|n| n == name) {
            return Some(i);
        }
        if self.converted.contains(name) {
            return None;
        }
        let color = self.color(name)?;
        // Placed files that define the same ink share its plate.
        if let Some(w) = self.placed.get(name)
            && let Some(i) = self.names.iter().position(|n| self.placed.get(n).is_some_and(|p| p.name == w.name) && self.color(n) == Some(color))
        {
            return Some(i);
        }
        self.names.push(name.to_owned());
        Some(self.names.len() - 1)
    }

    /// What solid paint `color`, linked to `swatch` at `tint`, prints on the plates; `None` when it
    /// is in process inks alone.
    fn solid(&mut self, color: &Color, swatch: Option<&str>, tint: f32, cmyk: bool) -> Option<Box<FillPlates>> {
        let name = swatch?;
        let tint = Tint::Flat(amount(tint));
        let (process, spots, registration) = if name == REGISTRATION {
            (planes_of(color, cmyk), vec![], Some(Registered { tint, beside: Tint::Flat(0.0) }))
        } else {
            ([[1.0; 3]; 2], vec![(self.index(name)?, tint)], None)
        };
        Some(Box::new(FillPlates { process, process_ramp: None, spots, registration, by_plate: true }))
    }

    /// [`Self::solid`] of a piece of a gradient mesh painted `paint`, whose patch mixes `inks`. A piece
    /// with Registration in it only counts as one that can't be made plate by plate, where there is a
    /// spot plate to print it on.
    fn mesh(&mut self, inks: &MeshInks, paint: &Paint, cmyk: bool) -> Option<Box<FillPlates>> {
        let (corners, weights) = inks.of(paint)?;
        let white = if cmyk { Color::cmyk(0.0, 0.0, 0.0, 0.0) } else { Color::WHITE };
        let mut colors = corners.each_ref().map(|(color, name, tint)| (*color, name.as_deref(), *tint));
        let mut spots: Vec<(usize, f32)> = vec![];
        let mut registration = false;
        for (corner, weight) in colors.iter_mut().zip(weights) {
            let (_, Some(name), tint) = *corner else { continue };
            registration |= name == REGISTRATION && tint > 0.0;
            let Some(ink) = self.index(name) else { continue };
            let printed = amount(tint) * weight;
            match spots.iter_mut().find(|(i, _)| *i == ink) {
                Some((_, sum)) => *sum += printed,
                None => spots.push((ink, printed)),
            }
            *corner = (white, None, 1.0);
        }
        if registration && spots.is_empty() {
            let names = self.doc.spot_ink_names();
            spots.push((names.iter().find_map(|name| self.index(name))?, 0.0));
        }
        if spots.is_empty() {
            return None;
        }
        let process = planes_of(&GradientMesh::mix_colors(colors, weights.map(f64::from)).0, cmyk);
        let spots = spots.into_iter().map(|(ink, tint)| (ink, Tint::Flat(tint))).collect();
        Some(Box::new(FillPlates { process, process_ramp: None, spots, registration: None, by_plate: !registration }))
    }

    /// [`Self::solid`] of gradient `g`. The inks of its stops mix evenly from stop to stop, or along
    /// the curve of a Perceptual gradient ([`Gradient::ink_mixes`]). Hue segments use linear ink
    /// ramps when their colors can be represented that way.
    fn gradient(&mut self, g: &Gradient, cmyk: bool) -> Option<Box<FillPlates>> {
        let inks: Vec<Option<usize>> = g.stops.iter().map(|s| s.swatch.as_deref().and_then(|name| self.index(name))).collect();
        let registered = |s: &GradientStop| s.swatch.as_deref() == Some(REGISTRATION);
        if inks.iter().all(Option::is_none) && !g.stops.iter().any(registered) {
            return None;
        }
        // `g` with the color of each stop replaced, which its place in the stops gives.
        let recolored = |color: &dyn Fn(usize, &GradientStop) -> Color| {
            let mut g = Gradient { method: Default::default(), ..g.clone() };
            g.stops.iter_mut().enumerate().for_each(|(i, s)| {
                let color = color(i, s);
                s.set_color(color, None);
            });
            g
        };
        let curve = if g.method.is_classic() { None } else { g.ink_mixes() };
        let by_plate = g.method.is_classic() || curve.is_some() || !g.stops.windows(2).any(|w| stops_need_color_mix(g.method, &w[0], &w[1]));
        // The `planes` of the stops of `g`, mixed as the inks are.
        let ramp = |g: &Gradient, planes: &dyn Fn(&Color) -> [f32; 3]| {
            let Some(curve) = &curve else { return Ramp::new(g, planes) };
            let own: Vec<[f32; 3]> = g.stops.iter().map(|s| planes(&s.color)).collect();
            let mixed = |&(offset, i, weight, opacity): &(f32, usize, f32, f32)| {
                let (a, b) = (own[i], own[(i + 1).min(own.len() - 1)]);
                let [r, g, b] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * weight);
                GradientStop { opacity, ..GradientStop::new(offset, Color::Rgb { r, g, b }) }
            };
            let mixed = Gradient::new(g.kind, curve.iter().map(mixed).collect());
            Ramp::new(&mixed, &|c| if let Color::Rgb { r, g, b } = *c { [r, g, b] } else { [0.0; 3] })
        };
        let amounts = |of: &dyn Fn(usize, &GradientStop) -> f32| {
            let g = recolored(&|i, s| Color::gray(amount(of(i, s))));
            Tint::Along(ramp(&g, &|c| c.to_rgb().map(|v| 1.0 - v)))
        };
        let tint = |prints: &dyn Fn(usize, &GradientStop) -> bool| amounts(&|i, s| if prints(i, s) { s.tint } else { 0.0 });
        let used: BTreeSet<usize> = inks.iter().flatten().copied().collect();
        let spots = used.into_iter().map(|ink| (ink, tint(&|i, _| inks[i] == Some(ink)))).collect();
        let beside = |i: usize, s: &GradientStop| match inks[i] {
            _ if registered(s) => 0.0,
            Some(_) => s.plates.into_iter().flatten().fold(amount(s.tint), f32::max),
            None => most_ink(&planes_of(&s.color, cmyk)),
        };
        let registration = g.stops.iter().any(registered).then(|| Registered { tint: tint(&|_, s| registered(s)), beside: amounts(&beside) });
        let white = if cmyk { Color::cmyk(0.0, 0.0, 0.0, 0.0) } else { Color::WHITE };
        // A stop's process plates print with its spot tint.
        let process = recolored(&|i, s| match (inks[i], s.plates) {
            (None, _) => s.color,
            (Some(_), Some([c, m, y, k])) => Color::cmyk(c, m, y, k),
            (Some(_), None) => white,
        });
        // As in the composite, a moved midpoint between two colors in inks mixes their inks.
        let process = process.with_ink_midpoints().filter(|_| cmyk && curve.is_none()).unwrap_or(process);
        let plane = |p: usize| ramp(&process, &|c| planes_of(c, cmyk)[p]);
        let process_ramp = Some(Box::new([plane(0), plane(1)]));
        Some(Box::new(FillPlates { process: [[1.0; 3]; 2], process_ramp, spots, registration, by_plate }))
    }
}

/// An ink amount within 0..1; one that is not a number prints nothing.
fn amount(tint: f32) -> f32 {
    if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 }
}

/// The most ink of colors `planes` ([`planes_of`]) on one plate.
fn most_ink(planes: &[[f32; 3]; 2]) -> f32 {
    planes.iter().flatten().fold(0.0, |most, paper| most.max(1.0 - paper))
}

/// The kept spot inks and the Registration of the fills that paint in a region.
pub(super) struct RegionSpots {
    /// The places of those inks in [`SpotInks::names`], ascending.
    pub(super) inks: Vec<usize>,
    /// Whether a fill there has Registration in it.
    pub(super) registration: bool,
    /// The places of the output's other spot plates, which print that Registration alone: at most two
    /// ([`SpotInks::unprinted`]).
    pub(super) others: Vec<usize>,
    /// Whether every blending mode ([`blends_inks`]) and gradient there works plate by plate.
    pub(super) by_plate: bool,
}

impl RegionSpots {
    /// The inks in `spots` and the Registration in the region of `elems` that `sources` cover; `None`
    /// without either. What an opaque fill covers is left out.
    pub(super) fn of(elems: &[Elem], sources: &[usize], spots: &SpotInks) -> Option<Self> {
        /// What the fills of a stack have, those under the last one that covers them left out.
        struct Stack {
            inks: BTreeSet<usize>,
            registration: bool,
            by_plate: bool,
            covers: bool,
        }
        impl Stack {
            const EMPTY: Stack = Stack { inks: BTreeSet::new(), registration: false, by_plate: true, covers: false };

            fn put(&mut self, over: Stack) {
                if over.covers {
                    *self = over;
                    return;
                }
                self.inks.extend(over.inks);
                self.registration |= over.registration;
                self.by_plate &= over.by_plate;
            }
        }
        fn fill(f: &Fill) -> Stack {
            let plates = f.plates.as_ref();
            Stack {
                inks: plates.iter().flat_map(|p| &p.spots).map(|(i, _)| *i).collect(),
                registration: plates.is_some_and(|p| p.registration.is_some()),
                by_plate: blends_inks(f.blend) && plates.is_none_or(|p| p.by_plate),
                covers: f.covers() && !f.leaves_inks,
            }
        }
        fn visit(elems: &[Elem], sources: &[usize]) -> Stack {
            let mut found = Stack::EMPTY;
            let inside = |shape: &usize| sources.binary_search(shape).is_ok();
            for e in in_region(elems, sources).filter(|e| e.opacity > 0.0) {
                let mut drawn = match &e.body {
                    Body::Fills { shape, fills } if inside(shape) => {
                        let mut drawn = Stack::EMPTY;
                        fills.iter().filter(|f| f.opacity > 0.0).for_each(|f| drawn.put(fill(f)));
                        drawn
                    }
                    Body::Group { clip, children } if clip.as_ref().is_none_or(inside) => visit(children, sources),
                    _ => continue,
                };
                drawn.by_plate &= blends_inks(e.blend);
                // A clear member of a knockout group opens what the ones under it cover.
                drawn.covers &= e.knockout != Knockout::On && !e.masked && e.opacity >= 1.0 && e.blend == BlendMode::Normal;
                found.put(drawn);
            }
            found
        }
        let Stack { inks, registration, by_plate, .. } = visit(elems, sources);
        let others = if registration { spots.unprinted(&inks) } else { vec![] };
        let found = RegionSpots { inks: inks.into_iter().collect(), registration, others, by_plate };
        (found.registration || !found.inks.is_empty()).then_some(found)
    }

    /// Whether the region has ink on a spot plate, which its composited color leaves out.
    pub(super) fn has_plates(&self) -> bool {
        !self.inks.is_empty() || !self.others.is_empty()
    }
}

impl Fill {
    /// How much of spot ink `ink` it prints when it is a solid fill.
    pub(super) fn solid_tint(&self, ink: usize) -> f32 {
        self.plates.as_ref().map_or(0.0, |p| p.tint(ink, None))
    }

    /// How much Registration it prints when it is a solid fill.
    pub(super) fn solid_registration(&self) -> f32 {
        self.plates.as_ref().map_or(0.0, |p| p.registered(None))
    }

    /// The most that it prints of any ink without its Registration, at place `along` of a gradient
    /// fill.
    fn beside_registration(&self, along: Option<f32>) -> f32 {
        let own = self.plates.as_deref();
        if let Some(registered) = own.and_then(|p| p.registration.as_ref()) {
            return registered.beside.at(along);
        }
        let (planes, ramp) = own.map_or((&self.planes, &self.ramp), |p| (&p.process, &p.process_ramp));
        let process = match (ramp, along) {
            (Some(ramps), Some(t)) => most_ink(&ramps.each_ref().map(|ramp| {
                let [x, y, z, _] = ramp.at(t);
                [x, y, z]
            })),
            _ => most_ink(planes),
        };
        own.into_iter().flat_map(|p| &p.spots).fold(process, |most, (_, tint)| most.max(tint.at(along)))
    }

    /// What a solid fill prints without its spot inks: C, M, Y and K in a CMYK document, else how
    /// much display R, G and B it takes from white, and 0.
    pub(super) fn solid_process(&self, cmyk: bool) -> [f32; 4] {
        let [color, k] = self.plates.as_ref().map_or(self.planes, |p| p.process);
        planes_cmyk(color, if cmyk { k[0] } else { 1.0 })
    }

    /// Whether the composed sample still has this gradient's color and alpha, including inks.
    pub fn unchanged_at(&self, t: f32, px: &Px, k: Option<f32>) -> bool {
        let Some(ramps) = &self.ramp else { return false };
        let source = ramps[0].at(t);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
        self.blend == BlendMode::Normal
            && near(self.opacity, 1.0)
            && source.iter().zip(px).all(|(a, b)| near(*a, *b))
            && k.is_none_or(|k| near(ramps[1].at(t)[0], k))
    }

    /// Whether it is an opaque solid paint that leaves the inks below it.
    pub(super) fn keeps_its_ink(&self) -> bool {
        self.leaves_inks && self.covers() && matches!(self.paint, Paint::Solid { .. })
    }

    /// Whether nothing under it affects the colors it composites.
    fn covers(&self) -> bool {
        self.opacity >= 1.0
            && self.blend == BlendMode::Normal
            && match &self.paint {
                Paint::Solid { .. } => true,
                Paint::Gradient(g) => !g.gradient.stops.is_empty() && g.gradient.stops.iter().all(|s| s.opacity >= 1.0),
                _ => false,
            }
    }
}

/// What color `c` composites as ([`Fill::planes`]), in a CMYK document when `cmyk`.
fn planes_of(c: &Color, cmyk: bool) -> [[f32; 3]; 2] {
    if cmyk {
        let cms = vectorcraft_color::cms::active();
        cmyk_planes(cms.to_cmyk(c, cms.settings().intent))
    } else {
        [c.to_rgb(); 2]
    }
}

/// Whether blend mode `b` gives a result that changes smoothly with the colors under and over it
/// (a polynomial of them), so that a few samples along a gradient show how its blended colors run.
fn smooth(b: BlendMode) -> bool {
    matches!(b, BlendMode::Normal | BlendMode::Multiply | BlendMode::Screen | BlendMode::Exclusion)
}

/// Where gradient art contributes, retaining clips before growing each part by its enclosing
/// effects. `n` is drawn on `grid`. A distant solid sibling must not enlarge these warning extents.
/// Each path keeps its fill rule, so the holes of one too complex to intersect stay open.
fn gradient_paths(n: &Node, grid: effects::PixelGrid) -> Vec<ReplacedArt> {
    if !n.visible || n.opacity <= 0.0 || n.is_guide() {
        return vec![];
    }
    let own = matches!(n.kind, NodeKind::Mesh(_))
        || n.appearance.items.iter().any(|i| i.visible() && i.opacity() > 0.0 && matches!(i.paint(), Paint::Gradient(_)));
    if own {
        if !has_effects(n)
            && !has_outward_contour(n)
            && let Some((path, rule)) = node_path(n)
        {
            // Warning geometry follows the painted area, including a stroke's holes. The
            // whole-object rectangle remains the rasterization geometry in Builder::elem.
            return n
                .appearance
                .items
                .iter()
                .filter(|i| i.visible() && i.opacity() > 0.0 && matches!(i.paint(), Paint::Gradient(_)))
                .filter_map(|i| match i {
                    super::AppearanceItem::Fill(_) => ReplacedArt::filling(path.clone(), rule),
                    // Brush artwork needs its resources; retain its conservative extents.
                    super::AppearanceItem::Stroke(st) if st.width > 0.0 && st.brush.is_some() => reach(n).map(ReplacedArt::within),
                    super::AppearanceItem::Stroke(st) if st.width > 0.0 => {
                        ReplacedArt::filling(effects::stroke::outline_region(&path, rule, st), FillRule::NonZero)
                    }
                    _ => None,
                })
                .collect();
        }
        return reach(n).map(ReplacedArt::within).into_iter().collect();
    }
    let Some(children) = n.children() else { return vec![] };
    // Symbol instances are placed as art already.
    let effects = has_effects(n).then(|| container_carry(&super::Document::new(0.0, 0.0).symbol_boxes(), n, grid)).flatten();
    let (from, grid) = effects.unwrap_or((0.0, grid));
    let (mask, members) = if n.clips() {
        let Some((mask, members)) = vectorcraft_doc::split_clipping_path(children) else { return vec![] };
        (Some(mask), members)
    } else {
        (None, children.iter().chain(&[]))
    };
    let mut paths: Vec<_> = members.flat_map(|c| gradient_paths(c, grid)).collect();
    if let Some(mask) = mask {
        let Some((clip, rule)) = effects::clip_outline(mask) else { return vec![] };
        let paint = mask.clip_paint();
        // The clipping path's fill paints behind the children inside the clip. Its stroke
        // paints over them outside the clip too; an enclosing clip still constrains both.
        if let Some(fill) = paint.fill {
            paths.extend(gradient_paths(&fill, grid));
        }
        paths = ClipArea::new(PathData::from_bezpath(&clip), rule).cut(paths);
        if let Some(stroke) = paint.stroke {
            paths.extend(gradient_paths(&stroke, grid));
        }
    }
    if from > 0.0 {
        paths = paths.iter().filter_map(ReplacedArt::shown_bounds).map(|b| ReplacedArt::within(b.inflate(from, from))).collect();
    }
    paths
}

/// Whether a region can draw `g` as a gradient of its composited colors: a linear or radial
/// gradient with stops that is not dithered.
fn ramps(g: &GradientPaint) -> bool {
    matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) && !g.gradient.dither && !g.gradient.stops.is_empty()
}

/// A placed gradient and its validated source span boundaries, shared by every region.
pub(super) struct PlacedRamp {
    pub(super) paint: GradientPaint,
    pub(super) places: Option<Vec<f32>>,
}

impl PlacedRamp {
    fn new(paint: GradientPaint) -> Self {
        let places = source_places(&paint.gradient);
        Self { paint, places }
    }
}

/// Source boundaries are prepared once, before any region samples the gradient.
pub(super) fn source_places(gradient: &vectorcraft_color::Gradient) -> Option<Vec<f32>> {
    #[cfg(any(test, feature = "test-access"))]
    SOURCE_PREPARATIONS.with(|n| n.set(n.get() + 1));
    let mut places: Option<Vec<f32>> = gradient.expanded().map(|(t, ..)| t.is_finite().then_some(t.clamp(0.0, 1.0))).collect();
    if let Some(places) = &mut places {
        places.extend([0.0, 1.0]);
        places.sort_by(f32::total_cmp);
        places.dedup();
    }
    places
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    static SOURCE_PREPARATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count boundary preparations during one flattening operation, without timing assertions.
#[cfg(any(test, feature = "test-access"))]
pub fn with_source_preparations<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = SOURCE_PREPARATIONS.with(std::cell::Cell::get);
    let result = f();
    let after = SOURCE_PREPARATIONS.with(std::cell::Cell::get);
    (result, after - before)
}

/// One object of the art being flattened, with the transparency the renderer gives it.
pub(super) struct Elem {
    opacity: f32,
    blend: BlendMode,
    isolate: bool,
    knockout: Knockout,
    knockout_shape: bool,
    /// An active opacity mask can hide parts of it that its knockout shape keeps.
    masked: bool,
    /// The key of the image it is a piece of ([`warp_piece_key`]).
    warp_piece: Option<String>,
    /// Blending inside reaches the backdrop ([`Node::blends_through`]).
    blends: bool,
    /// Inside a knockout group its children are elements of their own ([`Node::passes_knockout_through`]).
    pass_through: bool,
    /// Arrangement shapes of this element, including its descendants.
    shapes: std::ops::Range<usize>,
    body: Body,
}

impl Elem {
    /// `elems`, objects of a page in paint order, as the page draws them: in one knockout group without
    /// a look of its own when it is a `knockout` page.
    pub(super) fn on_page(elems: Vec<Self>, knockout: bool) -> Vec<Self> {
        let Some((first, last)) = elems.first().zip(elems.last()).filter(|_| knockout) else { return elems };
        vec![Self {
            opacity: 1.0,
            blend: BlendMode::Normal,
            isolate: false,
            knockout: Knockout::On,
            knockout_shape: false,
            masked: false,
            warp_piece: None,
            blends: elems.iter().any(|e| e.blend != BlendMode::Normal || (!e.isolate && e.blends)),
            pass_through: false,
            shapes: first.shapes.start..last.shapes.end,
            body: Body::Group { clip: None, children: elems },
        }]
    }
}

enum Body {
    /// Solid fills (bottom first) of arrangement shape `shape`.
    Fills { shape: usize, fills: Vec<Fill> },
    /// A group's children, clipped to arrangement shape `clip` in a clip group.
    Group { clip: Option<usize>, children: Vec<Elem> },
    /// Art without a solid or sampled gradient color: its regions are rasterized.
    Complex,
}

/// Builds the compositor's objects and the arrangement shapes they cover.
#[derive(Default)]
pub(super) struct Builder<'a> {
    /// The keys of the document's images with see-through pixels, in a file without transparency.
    pub(super) see_through_images: Option<&'a BTreeSet<String>>,
    /// The names of the swatches that print a spot ink.
    pub(super) spot_swatches: Option<&'a HashSet<String>>,
    pub(super) shapes: Vec<po::Shape>,
    pub(super) kinds: Vec<Kind>,
    /// Per shape, whether its art can leave parts of it open: it stands for the bounds of the art, a
    /// pattern fill, a gradient that fades out ([`fades_out`]) or an image with see-through pixels.
    pub(super) gapped: Vec<bool>,
    /// Per shape that stands for the bounds of art in which an object can erase art under it and paint
    /// nothing there, such as a clear or masked one in a knockout group, whether it does so outside
    /// other knockout groups too ([`clear_inside`]). `None` for every other shape.
    pub(super) clear_inside: Vec<Option<bool>>,
    /// Per shape, false for a separate non-solid fill row without positive opacity.
    pub(super) paints: Vec<bool>,
    /// Per shape, the gradient fill of a [`Kind::Ramp`] shape, placed in the document.
    pub(super) ramps: Vec<Option<Arc<PlacedRamp>>>,
    /// Per shape, whether a gradient or mesh paints in it, in art drawn as pixels too.
    pub(super) gradient_art: Vec<bool>,
    /// Gradient extents within a shape standing for a whole masked or effect-bearing object.
    pub(super) gradient_paths: Vec<Option<Vec<ReplacedArt>>>,
    /// Per shape, the clipping path of the innermost clip group it is in (a clipping path's own
    /// entry is the clip group around its group).
    pub(super) clip_of: Vec<Option<usize>>,
    /// The clipping path of the clip group being built.
    pub(super) clip: Option<usize>,
    /// Per shape, whether it is part of a wrap object, one with text wrap options; false for
    /// clipping paths.
    pub(super) wraps: Vec<bool>,
    /// Per shape, the outermost wrap object it is part of, by the place of that object's first shape.
    pub(super) wrap_object: Vec<Option<usize>>,
    /// The options of the art being built count.
    pub(super) counts_wraps: bool,
    /// The wrap object being built, as in [`Self::wrap_object`].
    pub(super) in_wrap: Option<usize>,
    /// The groups in the art that hold the fill of a clipping path that stays in the document.
    pub(super) clip_fills: Option<&'a HashSet<*const Node>>,
    /// Building one of [`Self::clip_fills`].
    pub(super) in_clip_fill: bool,
    /// Per shape, whether it is part of one of [`Self::clip_fills`].
    pub(super) clip_fill: Vec<bool>,
    /// The objects in the art that stay in the document under those that flatten.
    pub(super) staying: Option<&'a HashSet<*const Node>>,
    /// How many shapes there are up to the last one of [`Self::staying`].
    pub(super) staying_shapes: usize,
    /// The nodes being planned, by pointer, with the range of shapes each one contributes.
    pub(super) node_shapes: Option<Vec<(*const Node, std::ops::Range<usize>)>>,
    /// Building a CMYK document's art.
    pub(super) cmyk: bool,
    /// The pixels the art's effects run on.
    pub(super) grid: effects::PixelGrid,
    /// Set where overprinting fills leave the inks below them that they have none of: they knock out
    /// where it discards their white.
    pub(super) overprints: Option<DiscardWhite>,
    /// The spot inks the group keeps; `None` when it composites them as process colors.
    pub(super) spots: Option<SpotInks<'a>>,
}

impl Builder<'_> {
    /// What colour `c` composites as ([`Fill::planes`]).
    fn planes(&self, c: &Color) -> [[f32; 3]; 2] {
        planes_of(c, self.cmyk)
    }

    fn shape(&mut self, path: PathData, rule: FillRule, kind: Kind) -> Option<usize> {
        self.shape_with(path, rule, kind, None)
    }

    fn shape_with(&mut self, path: PathData, rule: FillRule, kind: Kind, ramp: Option<Arc<PlacedRamp>>) -> Option<usize> {
        path.bounds()?;
        self.shapes.push(po::Shape::new(path, rule, self.shapes.len() as u64));
        self.kinds.push(kind);
        self.paints.push(true);
        self.gapped.push(false);
        self.clear_inside.push(None);
        self.ramps.push(ramp);
        self.gradient_art.push(kind.is_gradient());
        self.gradient_paths.push(None);
        self.clip_of.push(self.clip);
        self.wraps.push(self.in_wrap.is_some());
        self.wrap_object.push(self.in_wrap);
        self.clip_fill.push(self.in_clip_fill);
        Some(self.shapes.len() - 1)
    }

    /// Whether part of a wrap object lies in the region `sources` cover (ascending), also under
    /// opaque art, where type runs around it too.
    pub(super) fn region_wraps(&self, sources: &[usize]) -> bool {
        sources.iter().any(|&i| self.wraps[i] && !self.hidden(i, sources))
    }

    /// The shape that stands for all of `n`: the rectangle it can paint in. It is part of a wrap
    /// object when one shows in `n`.
    fn bounds_shape(&mut self, n: &Node, kind: Kind) -> Option<usize> {
        let shape = self.shape(shapes::rectangle(reach(n)?), FillRule::NonZero, kind)?;
        self.gapped[shape] = true;
        self.clear_inside[shape] = clear_inside(n);
        self.wraps[shape] |= self.counts_wraps && shows_wrap_object(n);
        Some(shape)
    }

    /// Whether a clip group hides shape `shape` in the region `sources` cover (ascending): the
    /// region lies outside one of the clipping paths around the shape.
    pub(super) fn hidden(&self, shape: usize, sources: &[usize]) -> bool {
        let around = |shape: usize| self.clip_of.get(shape).copied().flatten();
        let mut clip = around(shape);
        while let Some(c) = clip {
            if sources.binary_search(&c).is_err() {
                return true;
            }
            clip = around(c);
        }
        false
    }

    /// A shape intersected with every enclosing clipping path. For shapes too complex to intersect,
    /// its outline there ([`Self::outline`]), or an empty path when that can take in gaps.
    pub(super) fn clipped_path(&self, shape: usize) -> PathData {
        self.clip_path(shape, self.shapes[shape].path.clone(), self.shapes[shape].rule).unwrap_or_else(|_| {
            let outline = self.outline(shape);
            if outline.exact { outline.path } else { PathData::default() }
        })
    }

    fn clip_path(&self, shape: usize, mut path: PathData, mut rule: FillRule) -> Result<PathData, po::PathOpsError> {
        let mut clip = self.clip_of[shape];
        while let Some(c) = clip {
            let mask = &self.shapes[c];
            path = po::try_boolean(&path, rule, &mask.path, mask.rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION)?;
            rule = FillRule::NonZero;
            clip = self.clip_of[c];
        }
        if rule == FillRule::NonZero {
            return Ok(path);
        }
        po::try_normalize(&path, rule)
    }

    /// Per shape, the box that it shows in: its bounds inside those of the clipping paths around it.
    /// `None` when that has no area. Invalid bounds are kept so the group cannot be divided.
    pub(super) fn shown_boxes(&self) -> Vec<Option<Rect>> {
        let mut boxes: Vec<Option<Rect>> = Vec::with_capacity(self.shapes.len());
        for (shape, clip) in self.shapes.iter().zip(&self.clip_of) {
            let own = shape.path.bounds();
            // A clipping path comes before the art inside it.
            let shown = match (own, clip) {
                (Some(a), Some(c)) if finite(&a) => boxes.get(*c).copied().flatten().map(|b| if finite(&b) { a.intersect(b) } else { b }),
                _ => own,
            };
            boxes.push(shown.filter(|b| !finite(b) || b.area() > 0.0));
        }
        boxes
    }

    /// Shape `shape` as an object of its own: its outline inside the clipping paths around it, for the
    /// non-zero rule and with every contour closed. `None` when nothing of it shows, when a path
    /// operation is refused and when `known` has too little work left for it.
    pub(super) fn whole_outline(&self, shape: usize, known: &mut WholeOutlines) -> Option<PathData> {
        let own = &self.shapes[shape];
        let bounds = own.path.bounds()?;
        let (mut path, mut rule) = (Cow::Borrowed(&own.path), own.rule);
        let mut clip = self.clip_of[shape];
        while let Some(c) = clip {
            let mask = &self.shapes[c];
            if !known.shows_all(c, mask, bounds) {
                known.spend(path.anchor_count() + mask.path.anchor_count())?;
                path = Cow::Owned(po::try_boolean(&path, rule, &mask.path, mask.rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION).ok()?);
                rule = FillRule::NonZero;
            }
            clip = self.clip_of[c];
        }
        if rule == FillRule::EvenOdd && !is_box(&path) {
            known.spend(path.anchor_count())?;
            path = Cow::Owned(po::try_normalize(&path, rule).ok()?);
        }
        let path = PathData::new(path.subpaths.iter().map(SubPath::closed_for_fill).collect());
        (!path.is_empty()).then_some(path)
    }

    /// Where the painted shapes lie inside their clipping paths, sharing each clip outline.
    pub(super) fn replaced(&self, paints: &[bool]) -> Vec<ReplacedArt> {
        let mut clips = HashMap::new();
        let clipped = |(i, _): (usize, &bool)| self.in_clips(i, self.area_of(i)?, &mut clips);
        paints.iter().enumerate().filter(|(_, paints)| **paints).filter_map(clipped).collect()
    }

    /// The area that shape `shape` fills, outside its clipping paths too.
    fn area_of(&self, shape: usize) -> Option<ReplacedArt> {
        let shape = &self.shapes[shape];
        ReplacedArt::filling(shape.path.clone(), shape.rule)
    }

    /// `art` of shape `shape` inside the clipping paths around it, whose areas `clips` keeps.
    fn in_clips(&self, shape: usize, mut art: ReplacedArt, clips: &mut HashMap<usize, ClipArea>) -> Option<ReplacedArt> {
        let mut clip = self.clip_of[shape];
        while let Some(c) = clip {
            art = art.inside(clips.entry(c).or_insert_with(|| ClipArea::new(self.shapes[c].path.clone(), self.shapes[c].rule)))?;
            clip = self.clip_of[c];
        }
        Some(art)
    }

    /// Whether `paint` prints a spot ink of the document.
    pub(super) fn is_spot(&self, paint: &Paint) -> bool {
        let spot = |link: &Option<String>| link.as_ref().zip(self.spot_swatches).is_some_and(|(name, spots)| spots.contains(name));
        match paint {
            Paint::Solid { swatch, .. } => spot(swatch),
            Paint::Gradient(g) => g.gradient.stops.iter().any(|s| spot(&s.swatch)),
            _ => false,
        }
    }

    /// Per shape, where its gradients show inside every clipping path around it.
    pub(super) fn gradients(&self) -> Vec<Vec<ReplacedArt>> {
        let mut clips = HashMap::new();
        let mut shown = |i: usize| -> Vec<ReplacedArt> {
            if !self.gradient_art[i] {
                return vec![];
            }
            let art = self.gradient_paths[i].clone().unwrap_or_else(|| self.area_of(i).into_iter().collect());
            art.into_iter().filter_map(|art| self.in_clips(i, art, &mut clips)).collect()
        };
        (0..self.shapes.len()).map(&mut shown).collect()
    }

    /// Empties the outlines of the shapes that lie wholly outside a clipping path around them, so that
    /// they do not cut the art under them into regions. The shapes keep their places, and the art
    /// composites as before. Those that type runs around in the result keep their outlines, and so do
    /// those left when the operation is canceled or [`HIDING_WORK`] runs out.
    pub(super) fn leave_out_clipped(&mut self) {
        self.leave_out_clipped_with_budget(HIDING_WORK);
    }

    /// [`Self::leave_out_clipped`] with the most work it does.
    fn leave_out_clipped_with_budget(&mut self, mut work: usize) {
        let mut extents: HashMap<usize, Option<Rect>> = HashMap::new();
        // The outlines of the clipping paths, for art inside their bounds.
        let mut clips: HashMap<usize, Option<ClipReach>> = HashMap::new();
        let mut lines = CLIP_LINES;
        let mut hidden = vec![];
        'shapes: for (i, shape) in self.shapes.iter().enumerate() {
            if work == 0 || vectorcraft_doc::cancel::is_cancelled() {
                break;
            }
            let mut clip = self.clip_of[i];
            if clip.is_none() || self.wraps[i] {
                continue;
            }
            let Some(bounds) = shape.path.bounds() else { continue };
            while let Some(c) = clip {
                if work == 0 || vectorcraft_doc::cancel::is_cancelled() {
                    break 'shapes;
                }
                work -= 1;
                let path = &self.shapes[c].path;
                let extent = *extents.entry(c).or_insert_with(|| path.bounds());
                let beside = extent.is_some_and(|b| !meet(b.inflate(CLOSE, CLOSE), bounds));
                let mut misses = || {
                    let outline = clips.entry(c).or_insert_with(|| ClipReach::new(path, &mut lines));
                    outline.as_ref().is_some_and(|outline| outline.misses(bounds, &mut work))
                };
                if beside || misses() {
                    hidden.push(i);
                    break;
                }
                clip = self.clip_of[c];
            }
        }
        for i in hidden {
            self.shapes[i].path = PathData::default();
            self.gradient_art[i] = false;
        }
    }

    /// Empties the outlines of the shapes of `elems` (what [`Self::elem`] made of the art) that lie
    /// wholly under one opaque fill, so that they do not cut the art over them into regions. The
    /// shapes keep their places, and the art composites as before. Stops looking when the operation
    /// is canceled or [`HIDING_WORK`] runs out. Returns the outlines, inside their clipping paths, of
    /// the hidden parts of wrap objects that show elsewhere, as type runs around those parts too.
    /// Under a fill that is part of a wrap object itself they are left out.
    pub(super) fn leave_out_hidden(&mut self, elems: &[Elem]) -> Vec<PathData> {
        let none = vec![false; self.shapes.len()];
        let mut holds_wraps = none.clone();
        for i in (0..none.len()).filter(|&i| self.wraps[i]) {
            let mut next = Some(i);
            while let Some(k) = next.filter(|&k| !holds_wraps[k]) {
                holds_wraps[k] = true;
                next = self.clip_of[k];
            }
        }
        let mut hiding = Hiding {
            shapes: &self.shapes,
            wraps: &self.wraps,
            holds_wraps: &holds_wraps,
            covers: Covers::default(),
            hidden: none.clone(),
            unwrapped: none.clone(),
            work: HIDING_WORK,
        };
        hiding.visit(elems, false);
        let Hiding { hidden, unwrapped, .. } = hiding;
        let of_object = |i: usize| self.wrap_object[i].filter(|_| self.wraps[i]);
        let shown: HashSet<usize> = (0..hidden.len()).filter(|&i| !hidden[i]).filter_map(of_object).collect();
        let covered = (0..hidden.len()).filter(|&i| hidden[i] && unwrapped[i] && of_object(i).is_some_and(|o| shown.contains(&o)));
        let mut outlines: Vec<PathData> = covered.map(|i| self.clipped_path(i)).filter(|path| !path.is_empty()).collect();
        // The fills of an object that are shapes of their own have its outline as well.
        outlines.dedup();
        for i in (0..hidden.len()).filter(|&i| hidden[i]) {
            self.shapes[i].path = PathData::default();
            self.gradient_art[i] = false;
            self.wraps[i] = false;
        }
        outlines
    }

    /// Per shape of `elems` (what [`Self::elem`] made of the art), whether it paints: clipping paths
    /// and shapes whose element or fills have no opacity do not.
    pub(super) fn painting(&self, elems: &[Elem]) -> Vec<bool> {
        /// Leaves out clipping paths and shapes whose element or fills have no opacity.
        fn unpainted(elems: &[Elem], paints: &mut [bool]) {
            for e in elems {
                if e.opacity > 0.0 {
                    match &e.body {
                        Body::Fills { shape, fills } => paints[*shape] = fills.iter().any(|f| f.opacity > 0.0),
                        Body::Group { clip, children } => {
                            if let Some(c) = clip {
                                paints[*c] = false;
                            }
                            unpainted(children, paints);
                        }
                        Body::Complex => {}
                    }
                } else {
                    paints[e.shapes.clone()].fill(false);
                }
            }
        }
        let mut paints = self.paints.clone();
        unpainted(elems, &mut paints);
        paints
    }

    /// Per shape of `elems` (what [`Self::elem`] made of the art), whether it is all that an object
    /// paints, hides the art below it and looks the same over any art. Neither the object nor a group
    /// around it is see-through, blended or masked. A knockout group has such shapes only when all of its
    /// members are like that.
    pub(super) fn solids(&self, elems: &[Elem]) -> Vec<bool> {
        let mut solids = vec![false; self.shapes.len()];
        mark_solids(elems, false, &mut solids);
        solids
    }

    /// Per shape of `elems` (what [`Self::elem`] made of the art), whether it can erase art in a
    /// knockout group and paint nothing there: a shape of an element at 0% opacity, of one with an
    /// active opacity mask or of a piece of a mesh-warped image over other art, or one that stands for
    /// art that holds such an element. An element whose opacity and mask define its knockout shape
    /// ([`Node::knockout_shape`]) erases only where it paints.
    pub(super) fn erasing(&self, elems: &[Elem]) -> Vec<bool> {
        let mut erasing = vec![false; self.shapes.len()];
        self.mark_erasing(elems, false, &mut erasing);
        erasing
    }

    /// [`Self::erasing`] for the members of a group, a knockout group or not.
    fn mark_erasing(&self, elems: &[Elem], knockout: bool, erasing: &mut [bool]) {
        let elems = if knockout { knockout_elements(elems, None) } else { elems.iter().collect() };
        let mut below = PieceBackdrop::default();
        for e in elems {
            let piece_erases = below.erased_by(e.warp_piece.as_deref());
            if knockout && !e.knockout_shape {
                if piece_erases {
                    erasing[e.shapes.clone()].fill(true);
                } else if e.opacity <= 0.0 || e.masked {
                    self.mark_drawn(e, erasing);
                }
            }
            if e.opacity <= 0.0 {
                continue;
            }
            let knocks_out = e.knockout.resolve(knockout);
            match &e.body {
                Body::Group { children, .. } => self.mark_erasing(children, knocks_out, erasing),
                Body::Complex => {
                    for i in e.shapes.clone() {
                        erasing[i] |= self.clear_inside[i].is_some_and(|inside| inside || knocks_out);
                    }
                }
                Body::Fills { .. } => {}
            }
        }
    }

    /// Marks the shapes that `e` draws at full opacity.
    fn mark_drawn(&self, e: &Elem, drawn: &mut [bool]) {
        match &e.body {
            Body::Group { children, .. } => children.iter().filter(|c| c.opacity > 0.0).for_each(|c| self.mark_drawn(c, drawn)),
            Body::Fills { .. } | Body::Complex => {
                drawn[e.shapes.clone()].copy_from_slice(&self.paints[e.shapes.clone()]);
                if let Body::Fills { shape, fills } = &e.body {
                    drawn[*shape] = fills.iter().any(|f| f.opacity > 0.0);
                }
            }
        }
    }

    /// The region `path`, covered by `sources` (ascending), where one of the `erasing` shapes
    /// ([`Self::erasing`]) lies over art that paints ([`Self::painting`]) or stands for art that can
    /// hold it.
    pub(super) fn erased_region(&self, erasing: &[bool], paints: &[bool], sources: &[usize], path: &PathData) -> Option<ReplacedArt> {
        let shown = |i: usize| !self.hidden(i, sources);
        let painted = sources.iter().position(|&i| paints[i] && shown(i))?;
        let over_art = |place: usize, i: usize| place > 0 || self.clear_inside[i].is_some();
        let erased = sources[painted..].iter().enumerate().any(|(place, &i)| erasing[i] && over_art(place, i) && shown(i));
        erased.then(|| ReplacedArt::filling(path.clone(), FillRule::NonZero)).flatten()
    }

    /// Where the `erasing` shapes ([`Self::erasing`]) of art without regions lie on its `silhouette`
    /// ([`Self::silhouette`] of `elems`, worked out here when `None`). A shape counts when its bounds
    /// meet those of all the art that paints below it, or when it stands for art that can hold what it
    /// erases.
    pub(super) fn erased_areas(&self, elems: &[Elem], erasing: &[bool], silhouette: Option<&PathData>) -> Vec<ReplacedArt> {
        if !erasing.contains(&true) {
            return vec![];
        }
        let mut below: Option<Rect> = None;
        let mut over_art = vec![false; self.shapes.len()];
        for (i, paints) in self.painting(elems).into_iter().enumerate() {
            let bounds = self.shapes[i].path.bounds();
            let meets = || below.zip(bounds).is_some_and(|(a, b)| a.intersect(b).area() > 0.0);
            over_art[i] = erasing[i] && (self.clear_inside[i].is_some() || meets());
            if paints {
                below = craft_geom::union_opt(below, bounds);
            }
        }
        if !over_art.contains(&true) {
            return vec![];
        }
        let silhouette = silhouette.cloned().unwrap_or_else(|| self.silhouette(elems, 0).0);
        ClipArea::new(silhouette, FillRule::NonZero).cut(self.replaced(&over_art))
    }

    /// Whether each shape can leave parts of its area open, including when knockout art erases it.
    pub(super) fn leaves_open(&self, elems: &[Elem]) -> Vec<bool> {
        fn has_knockout(elems: &[Elem]) -> bool {
            elems.iter().any(|e| match &e.body {
                Body::Group { children, .. } => e.knockout == Knockout::On || has_knockout(children),
                _ => false,
            })
        }
        if has_knockout(elems) { vec![true; self.shapes.len()] } else { self.gapped.clone() }
    }

    /// The bounds of the painting shapes whose art can leave parts of them open ([`Self::leaves_open`]),
    /// inside the clipping paths around them.
    pub(super) fn gapped_bounds(&self, elems: &[Elem]) -> Vec<PathData> {
        let paints = self.painting(elems);
        let leaves_open = self.leaves_open(elems);
        let open = (0..self.shapes.len()).filter(|&i| paints[i] && leaves_open[i]);
        open.filter_map(|i| self.outline(i).path.bounds()).map(shapes::rectangle).collect()
    }

    /// Where `elems` (what [`Self::elem`] made of the art) paint, as one non-zero path: the outline
    /// of each painting shape inside the clipping paths around it ([`Self::outline`]). The shapes
    /// are not cut by each other as [`po::regions`] cuts them, so art too complex for an
    /// arrangement has a silhouette too. Empty when nothing painted has an area. A canceled
    /// operation leaves shapes out. Also returns the bounds of each outline that can cover more
    /// than its shape paints ([`Outline::exact`]). The shapes before `first` are left out, and so are
    /// those inside one of the [`BACKGROUNDS`] largest upright rectangles that no clipping path cuts:
    /// the outline of that rectangle covers them.
    pub(super) fn silhouette(&self, elems: &[Elem], first: usize) -> (PathData, Vec<PathData>) {
        let paints = self.painting(elems);
        let bounds = |i: usize| self.shapes[i].path.bounds();
        let painting = || (first..self.shapes.len()).filter(|&i| paints[i]);
        let boxes = painting().filter(|&i| self.clip_of[i].is_none() && is_box(&self.shapes[i].path));
        let mut largest: Vec<(usize, Rect)> = boxes.filter_map(|i| bounds(i).map(|b| (i, b))).collect();
        largest.sort_by(|(_, a), (_, b)| b.area().total_cmp(&a.area()));
        largest.truncate(BACKGROUNDS);
        // A rectangle is covered by those before it only, so one of two equal ones stays.
        let covered = |i: usize| bounds(i).is_some_and(|b| largest.iter().take_while(|(k, _)| *k != i).any(|(_, over)| over.union(b) == *over));
        let shapes = painting().take_while(|_| !vectorcraft_doc::cancel::is_cancelled()).filter(|&i| !covered(i));
        let (mut silhouette, mut loose) = (PathData::default(), vec![]);
        for outline in shapes.map(|i| self.outline(i)) {
            if !outline.exact {
                loose.extend(outline.path.bounds().map(shapes::rectangle));
            }
            silhouette.subpaths.extend(outline.path.subpaths);
        }
        (silhouette, loose)
    }

    /// Shape `shape` as a clockwise outline ([`clockwise_outline`]) inside its enclosing clipping
    /// paths ([`Self::clip_outline`]).
    fn outline(&self, shape: usize) -> Outline {
        let bounds = self.clip_of[shape].and_then(|c| self.shapes[c].path.bounds());
        self.clip_outline(shape, outline_for_clip(&self.shapes[shape].path, self.shapes[shape].rule, bounds))
    }

    /// Clips a clockwise outline by every enclosing mask. If the whole intersection is refused,
    /// clips contour by contour against the mask contours that meet the outline's bounds
    /// ([`clip_by_contours`]). If that is refused too, uses the mask inside the overlap of the bounds,
    /// or the overlap rectangle when the mask can't be cut to it.
    fn clip_outline(&self, shape: usize, outline: Outline) -> Outline {
        let Outline { mut path, mut exact } = outline;
        let mut clip = self.clip_of[shape];
        while let Some(c) = clip {
            let mask = &self.shapes[c];
            let Some(meets) = path.bounds().zip(mask.path.bounds()).map(|(a, b)| a.intersect(b)).filter(|b| b.area() > 0.0) else {
                return Outline { path: PathData::default(), exact: true };
            };
            path = if let Ok(inside) = po::try_boolean(&path, FillRule::NonZero, &mask.path, mask.rule, po::BoolOp::Intersect, THIN) {
                clockwise(inside)
            } else if let Some(inside) = clip_by_contours(&path, &mask.path, mask.rule) {
                exact &= inside.exact;
                inside.path
            } else {
                exact = false;
                if mask.path.bounds() == Some(meets) {
                    // The whole mask lies inside the overlap.
                    clockwise_outline(&mask.path, mask.rule).path
                } else {
                    let rect = shapes::rectangle(meets);
                    clockwise(po::try_boolean(&mask.path, mask.rule, &rect, FillRule::NonZero, po::BoolOp::Intersect, THIN).unwrap_or(rect))
                }
            };
            clip = self.clip_of[c];
        }
        Outline { path, exact }
    }

    /// Builds the compositor element for `n`, or returns `None` if there is no element for it.
    /// With [`Self::node_shapes`] set, records the node pointer and the range of shapes that the
    /// node and its members add. That range can be empty.
    pub(super) fn elem(&mut self, n: &Node) -> Option<Elem> {
        let first = self.shapes.len();
        let (outer, in_clip_fill) = (self.in_wrap, self.in_clip_fill);
        self.in_wrap = outer.or((self.counts_wraps && is_wrap_object(n)).then_some(self.shapes.len()));
        self.in_clip_fill |= self.clip_fills.is_some_and(|fills| fills.contains(&std::ptr::from_ref(n)));
        let elem = self.elem_of(n);
        if let Some(nodes) = &mut self.node_shapes {
            nodes.push((std::ptr::from_ref(n), first..self.shapes.len()));
        }
        if self.staying.is_some_and(|staying| staying.contains(&std::ptr::from_ref(n))) {
            self.staying_shapes = self.shapes.len();
        }
        (self.in_wrap, self.in_clip_fill) = (outer, in_clip_fill);
        elem
    }

    fn elem_of(&mut self, n: &Node) -> Option<Elem> {
        if !n.visible || n.is_guide() {
            return None;
        }
        let start = self.shapes.len();
        // The compositor models the clipping outline, but not its fill behind the children
        // or its unclipped stroke above them. Render painted clips as a whole so both paints
        // keep their ordering, effects and transparency. Unpainted clips still fit gradients.
        let painted_clip = n.clipping_path().is_some_and(|mask| {
            let paint = mask.clip_paint();
            paint.fill.is_some() || paint.stroke.is_some()
        });
        // An outward contour contributes past the original path used by the vector arrangement.
        let body = if masked(n) || has_effects(n) || painted_clip || has_outward_contour(n) {
            let shape = self.bounds_shape(n, Kind::Other)?;
            let paths = gradient_paths(n, self.grid);
            self.gradient_art[shape] = !paths.is_empty();
            self.gradient_paths[shape] = Some(paths);
            Body::Complex
        } else {
            match &n.kind {
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                    let (clip, rest) = if n.clips() {
                        let (first, rest) = vectorcraft_doc::split_clipping_path(children)?;
                        // Nothing to clip by hides the clipped art.
                        let (bp, rule) = effects::clip_outline(first)?;
                        let clip = self.shape(PathData::from_bezpath(&bp), rule, Kind::Vector)?;
                        self.wraps[clip] = false;
                        // Type runs around a clipping path with options as around what it clips.
                        self.in_wrap = self.in_wrap.or((self.counts_wraps && wraps_clip_region(first)).then_some(clip));
                        (Some(clip), rest)
                    } else {
                        (None, children.iter().chain(&[]))
                    };
                    let outer = self.clip;
                    self.clip = clip.or(outer);
                    let children = rest.filter_map(|c| self.elem(c)).collect();
                    self.clip = outer;
                    Body::Group { clip, children }
                }
                NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                    let (path, rule) = node_path(n)?;
                    let shown = || n.appearance.items.iter().filter(|i| i.is_fill() && i.visible() && !i.paint().is_none());
                    // One linear or radial gradient composites with the solids, one place along it at
                    // a time; with two, a region's color depends on two places at once.
                    let one_ramp = shown().filter(|i| matches!(i.paint(), Paint::Gradient(g) if ramps(g))).count() == 1;
                    let mut ramp = None;
                    let mut fills = vec![];
                    for item in shown() {
                        // A piece in another color than its mesh gave it has the ink of that color.
                        let mesh_inks = match item {
                            super::AppearanceItem::Fill(f) => f.mesh_inks.as_ref().filter(|inks| inks.of(&f.paint).is_some()),
                            super::AppearanceItem::Stroke(_) => None,
                        };
                        let discard_white = self.overprints.as_ref().filter(|_| item.overprint() && item.blend() == BlendMode::Normal);
                        let leaves_inks = discard_white.is_some_and(|d| !d.discards(item.paint()));
                        let fill = |planes, ramp, plates| Fill {
                            planes,
                            opacity: item.opacity(),
                            blend: item.blend(),
                            paint: item.paint().clone(),
                            overprint: item.overprint(),
                            mesh_inks: mesh_inks.cloned(),
                            leaves_inks,
                            ramp,
                            plates,
                        };
                        let cmyk = self.cmyk;
                        match item.paint() {
                            Paint::Solid { color, swatch, tint } => {
                                let plates = self.spots.as_mut().and_then(|s| match mesh_inks {
                                    Some(inks) => s.mesh(inks, item.paint(), cmyk),
                                    None => s.solid(color, swatch.as_deref(), *tint, cmyk),
                                });
                                fills.push(fill(self.planes(color), None, plates));
                            }
                            Paint::Gradient(g) if one_ramp && ramps(g) => {
                                // Placed where the renderer fits it: on the object's geometric bounds.
                                let mut placed = (**g).clone();
                                placed.pin(n.geometric_bounds().or_else(|| path.bounds()).unwrap_or_default());
                                let plates = self.spots.as_mut().and_then(|s| s.gradient(&placed.gradient, cmyk));
                                // The canvas mixes the inks at a moved midpoint between two colors in inks.
                                if let Some(black) = placed.gradient.with_ink_midpoints().filter(|_| cmyk) {
                                    placed.gradient = black;
                                }
                                let plane = |p: usize| Ramp::new(&placed.gradient, &|c| planes_of(c, cmyk)[p]);
                                fills.push(fill([[0.0; 3]; 2], Some(Box::new([plane(0), plane(1)])), plates));
                                ramp = Some(Arc::new(PlacedRamp::new(placed)));
                            }
                            p => {
                                let kind = if matches!(p, Paint::Gradient(_)) { Kind::Gradient } else { Kind::Other };
                                if let Some(shape) = self.shape(path.clone(), rule, kind) {
                                    self.paints[shape] = item.opacity() > 0.0;
                                    self.gapped[shape] = !matches!(p, Paint::Gradient(g) if !fades_out(g));
                                }
                            }
                        }
                    }
                    let kind = if ramp.is_some() { Kind::Ramp } else { Kind::Vector };
                    if fills.is_empty() {
                        Body::Complex
                    } else {
                        let covers = |f: &Fill| f.opacity > 0.0 && !matches!(&f.paint, Paint::Gradient(g) if fades_out(g));
                        let gapped = !fills.iter().any(covers);
                        let shape = self.shape_with(path, rule, kind, ramp)?;
                        self.gapped[shape] = gapped;
                        Body::Fills { shape, fills }
                    }
                }
                NodeKind::Image(im) => {
                    // A distorted image's frame joins its corners.
                    let frame = match n.image_frame().filter(|_| n.is_distorted_image()) {
                        Some(bp) => PathData::from_bezpath(&bp),
                        None => shapes::rectangle(Rect::new(0.0, 0.0, im.width as f64, im.height as f64)).transformed(im.xf),
                    };
                    let shape = self.shape(frame, FillRule::NonZero, Kind::Other)?;
                    // A color drawn in a gray image's ink leaves its white pixels clear.
                    let colorized = n.extras().colorize.is_some() && !n.colorize_opaque();
                    self.gapped[shape] = colorized || self.see_through_images.is_some_and(|keys| draws_image(n, keys));
                    Body::Complex
                }
                NodeKind::Mesh(_) => {
                    self.bounds_shape(n, Kind::Gradient)?;
                    Body::Complex
                }
                _ => {
                    self.bounds_shape(n, Kind::Other)?;
                    Body::Complex
                }
            }
        };
        let warp_piece = warp_piece_key(n).map(str::to_owned);
        Some(Elem {
            opacity: n.opacity,
            blend: n.blend,
            isolate: n.isolate,
            knockout: n.knockout,
            knockout_shape: n.knockout_shape,
            masked: masked(n) && warp_piece.is_none(),
            warp_piece,
            // An overprint inside reaches the art below it as blending does.
            blends: n.blends_through() || (self.overprints.is_some() && n.blend == BlendMode::Normal && n.has_overprint()),
            pass_through: n.passes_knockout_through(),
            shapes: start..self.shapes.len(),
            body,
        })
    }
}

/// Marks the shapes of [`Builder::solids`] among those of `elems`, the members of a group that is a
/// knockout group or not. Returns whether every member paints with such shapes alone.
fn mark_solids(elems: &[Elem], knockout: bool, solids: &mut [bool]) -> bool {
    let mut all = true;
    for e in elems {
        let plain = e.opacity >= 1.0 && e.blend == BlendMode::Normal && !e.masked && e.warp_piece.is_none();
        all &= plain
            && match &e.body {
                // The fills of an object that are shapes of their own are not among these.
                Body::Fills { shape, fills } => {
                    solids[*shape] = e.shapes.len() == 1 && fills.iter().any(|f| f.covers() && !f.leaves_inks);
                    solids[*shape]
                }
                Body::Group { children, .. } => mark_solids(children, e.knockout.resolve(knockout), solids),
                Body::Complex => false,
            };
    }
    // A member that shows the art below it there erases the other members under it.
    if knockout && !all {
        for e in elems {
            solids[e.shapes.clone()].fill(false);
        }
    }
    all
}

/// The most anchors that the path operations of [`Builder::whole_outline`] take for one group.
const WHOLE_WORK: usize = 1 << 21;

/// What [`Builder::whole_outline`] knows of the clipping paths of a group, and the work it has left.
pub(super) struct WholeOutlines {
    /// The outlines of the clipping paths it has looked at.
    clips: HashMap<usize, Option<ClipReach>>,
    /// How many lines the outlines of the others can have.
    lines: usize,
    /// How many lines the queries of [`Self::shows_all`] can still look at.
    work: usize,
    /// How many anchors its path operations can still take.
    anchors: usize,
}

impl Default for WholeOutlines {
    fn default() -> Self {
        Self::with_anchors(WHOLE_WORK)
    }
}

impl WholeOutlines {
    /// Sets the shared allowance for anchors in path operations.
    pub(super) fn with_anchors(anchors: usize) -> Self {
        Self { clips: HashMap::new(), lines: CLIP_LINES, work: HIDING_WORK, anchors }
    }

    /// Whether clipping path `mask`, shape `shape`, hides nothing of `r`. `false` too when it is no
    /// rectangle and there is too little work left to tell.
    pub(super) fn shows_all(&mut self, shape: usize, mask: &po::Shape, r: Rect) -> bool {
        if is_box(&mask.path) {
            return mask.path.bounds().is_some_and(|b| b.union(r) == b);
        }
        let outline = self.clips.entry(shape).or_insert_with(|| ClipReach::new(&mask.path, &mut self.lines));
        outline.as_ref().is_some_and(|outline| outline.surrounds_within(r, mask.rule, &mut self.work))
    }

    /// Takes the work of a path operation on `anchors` anchors, `None` when there is less left.
    pub(super) fn spend(&mut self, anchors: usize) -> Option<()> {
        self.anchors = self.anchors.checked_sub(anchors)?;
        Some(())
    }
}

/// The most work [`Builder::leave_out_hidden`] does for one group, in comparisons of bounds, and
/// [`Builder::leave_out_clipped`] and [`WholeOutlines::shows_all`], in comparisons with a line. The shapes
/// left when it runs out keep their outlines, and count as cut by the clipping paths around them.
const HIDING_WORK: usize = 1 << 27;

/// The most lines that the outlines [`Builder::leave_out_clipped`] keeps of the clipping paths of one
/// group have together. Art inside the bounds of the others keeps its outline.
const CLIP_LINES: usize = 1 << 21;

/// The comparisons that count as much work as one anchor in the path operations.
const ANCHOR_WORK: usize = 256;

/// The comparisons that count as much work as one anchor in the tests [`lies_in`] makes before a path
/// operation.
const TESTED_WORK: usize = 32;

/// Where the level lines are that [`sticks_out`] looks at, in shares of the height of a shape.
const TESTED_LEVELS: [f64; 3] = [0.5, 0.125, 0.875];

/// How many places it looks at on each of them.
const TESTED_PLACES: usize = 4;

/// How many covers in a row [`Covers`] passes over with one comparison.
const COVER_BLOCK: usize = 64;

#[cfg(test)]
thread_local! {
    /// The path operations that [`lies_in`] made on this thread.
    static COVER_OPERATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An opaque fill that hides what lies under it.
struct Cover {
    /// Its arrangement shape.
    shape: usize,
    /// The clipping paths around it that are not around the art being looked at.
    clips: Vec<usize>,
    /// Where it can hide something: its bounds inside those of the clipping paths.
    bounds: Rect,
}

/// Opaque fills, in the order they were found.
#[derive(Default)]
struct Covers {
    list: Vec<Cover>,
    /// For each [`COVER_BLOCK`] of them in a row, a rectangle that holds their bounds.
    blocks: Vec<Rect>,
}

impl Covers {
    fn push(&mut self, cover: Cover) {
        if self.list.len().is_multiple_of(COVER_BLOCK) {
            self.blocks.push(cover.bounds);
        } else if let Some(block) = self.blocks.last_mut() {
            *block = block.union(cover.bounds);
        }
        self.list.push(cover);
    }

    /// Leaves only the first `len` of them.
    fn truncate(&mut self, len: usize) {
        self.list.truncate(len);
        self.update_blocks(len);
    }

    /// Makes [`Self::blocks`] anew from the one that cover `first` is in.
    fn update_blocks(&mut self, first: usize) {
        let whole = first / COVER_BLOCK;
        self.blocks.truncate(whole);
        let around = |covers: &[Cover]| covers.iter().map(|c| c.bounds).reduce(|a, b| a.union(b));
        self.blocks.extend(self.list[whole * COVER_BLOCK..].chunks(COVER_BLOCK).filter_map(around));
    }
}

/// Finds the shapes that lie wholly under an opaque fill ([`Builder::leave_out_hidden`]).
struct Hiding<'a> {
    shapes: &'a [po::Shape],
    /// [`Builder::wraps`].
    wraps: &'a [bool],
    /// The same, with the clipping paths around those shapes.
    holds_wraps: &'a [bool],
    /// The opaque fills over the art being looked at.
    covers: Covers,
    /// Per shape, whether one of them hides it.
    hidden: Vec<bool>,
    /// Per hidden shape in [`Self::holds_wraps`], whether no fill that hides it is part of a wrap
    /// object.
    unwrapped: Vec<bool>,
    work: usize,
}

impl Hiding<'_> {
    /// Looks at `elems` (paint order) from the top down, and returns whether there are any and all of
    /// them are hidden. The covers found in them stay in [`Self::covers`]. `enclosing` is whether the
    /// group they are in knocks out.
    fn visit(&mut self, elems: &[Elem], enclosing: bool) -> bool {
        let mut all = !elems.is_empty();
        for e in elems.iter().rev() {
            if self.work == 0 || vectorcraft_doc::cancel::is_cancelled() {
                return false;
            }
            all &= self.look_at(e, enclosing);
        }
        all
    }

    /// Whether `e` is hidden: marks its hidden shapes, and adds the opaque fills in it to
    /// [`Self::covers`] if they hide what is under `e` too.
    fn look_at(&mut self, e: &Elem, enclosing: bool) -> bool {
        let shows_through = e.opacity < 1.0 || e.blend != BlendMode::Normal;
        let Body::Group { clip, children } = &e.body else {
            // The fills of an object that are shapes of their own have its outline as well.
            let hidden = !e.shapes.is_empty() && e.shapes.clone().all(|i| self.is_hidden(i));
            if hidden {
                self.hidden[e.shapes.clone()].fill(true);
            } else if let Body::Fills { shape, fills } = &e.body
                && !shows_through
                && fills.iter().any(|f| f.covers() && !f.overprint)
                && let Some(bounds) = self.shapes[*shape].path.bounds()
            {
                self.covers.push(Cover { shape: *shape, clips: vec![], bounds });
            }
            return hidden;
        };
        // What a clipping path shows lies inside it.
        if let Some(c) = clip
            && self.is_hidden(*c)
        {
            self.hidden[e.shapes.clone()].fill(true);
            let unwrapped = self.unwrapped[*c];
            self.unwrapped[e.shapes.clone()].fill(unwrapped);
            return true;
        }
        let over = self.covers.list.len();
        let knocks_out = e.knockout.resolve(enclosing);
        let hidden = self.visit(children, knocks_out);
        if let Some(c) = clip
            && hidden
        {
            self.hidden[*c] = true;
        }
        // Art over a cover in a knockout group can erase it.
        if shows_through || knocks_out {
            self.covers.truncate(over);
        } else if let Some(c) = clip {
            let within = self.shapes[*c].path.bounds().unwrap_or_default();
            for cover in &mut self.covers.list[over..] {
                cover.clips.push(*c);
                cover.bounds = cover.bounds.intersect(within);
            }
            self.covers.update_blocks(over);
        }
        hidden
    }

    /// Whether shape `shape` lies wholly under one of [`Self::covers`].
    fn is_hidden(&mut self, shape: usize) -> bool {
        let Some(bounds) = self.shapes[shape].path.bounds() else { return false };
        let hidden = self.is_under(shape, bounds, false);
        self.unwrapped[shape] = hidden && self.holds_wraps[shape] && !self.is_under(shape, bounds, true);
        hidden
    }

    /// Whether shape `shape`, whose bounds are `bounds`, lies wholly under one of [`Self::covers`], of
    /// which only those that are part of a wrap object count with `of_wraps`.
    fn is_under(&mut self, shape: usize, bounds: Rect, of_wraps: bool) -> bool {
        let (shapes, wraps, work) = (self.shapes, self.wraps, &mut self.work);
        for (block, covers) in self.covers.blocks.iter().zip(self.covers.list.chunks(COVER_BLOCK)) {
            *work = work.saturating_sub(1);
            if !rect_holds(*block, bounds) {
                continue;
            }
            *work = work.saturating_sub(covers.len());
            let mut around = covers.iter().filter(|c| (!of_wraps || wraps[c.shape]) && rect_holds(c.bounds, bounds));
            if around.any(|c| std::iter::once(&c.shape).chain(&c.clips).all(|&over| lies_in(&shapes[shape], bounds, &shapes[over], work))) {
                return true;
            }
        }
        false
    }
}

/// Whether `outer`, made larger by [`THIN`] on each side, holds `inner`.
fn rect_holds(outer: Rect, inner: Rect) -> bool {
    let outer = outer.inflate(THIN, THIN);
    outer.union(inner) == outer
}

/// Whether `shape`, whose bounds `bounds` lie in those of `over`, lies in `over` itself. `false` when
/// that can't be resolved, or when there is less than the needed `work` left, which is then used up.
fn lies_in(shape: &po::Shape, bounds: Rect, over: &po::Shape, work: &mut usize) -> bool {
    if is_box(&over.path) {
        return true;
    }
    let anchors = shape.path.anchor_count().saturating_add(over.path.anchor_count());
    if !spend(work, anchors.saturating_mul(TESTED_WORK)) {
        return false;
    }
    let outline = filled_outline(&over.path);
    if encloses(&outline, over.rule, bounds) == Some(true) {
        return true;
    }
    if sticks_out(shape, bounds, &outline, over.rule) || !spend(work, anchors.saturating_mul(ANCHOR_WORK)) {
        return false;
    }
    #[cfg(test)]
    COVER_OPERATIONS.set(COVER_OPERATIONS.get() + 1);
    po::try_boolean_checked(&shape.path, shape.rule, &over.path, over.rule, po::BoolOp::Difference, THIN).is_ok_and(|rest| rest.is_empty())
}

/// The outline of the area that a fill of `path` paints: open contours are closed with a line.
fn filled_outline(path: &PathData) -> BezPath {
    let mut outline = BezPath::new();
    for sp in &path.subpaths {
        sp.closed_for_fill().to_bezpath_into(&mut outline);
    }
    outline
}

/// Whether `outline` encloses all of `r` by the fill rule `rule`, or none of it. `None` when it can come as
/// near `r` as [`THIN`].
fn encloses(outline: &BezPath, rule: FillRule, r: Rect) -> Option<bool> {
    let near = r.inflate(THIN, THIN);
    let clear = outline.segments().all(|s| passes_by(s.to_cubic(), near));
    clear.then(|| {
        let winding = outline.winding(r.center());
        if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 }
    })
}

/// Whether the control points of `c` lie beside `r`, or all on one side of it across the line between the
/// ends of `c`. The curve keeps out of `r` then.
fn passes_by(c: CubicBez, r: Rect) -> bool {
    let hull = Rect::from_points(c.p0, c.p3).union_pt(c.p1).union_pt(c.p2);
    let apart = || {
        let across = |p: Point| (c.p3 - c.p0).cross(p - c.p0);
        let own = [c.p0, c.p1, c.p2, c.p3].map(across);
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| across(p.into()));
        let all = |side: fn(f64, f64) -> bool| own.iter().all(|&a| corners.iter().all(|&b| side(a, b)));
        all(|a, b| a < b) || all(|a, b| a > b)
    };
    c.is_finite() && (!meet(r, hull) || apart())
}

/// Whether a place in `shape`, whose bounds are `bounds`, is seen outside the area that `over` encloses by
/// the fill rule `rule`. The places looked at lie halfway between two crossings of a level line with the
/// outline of `shape`.
fn sticks_out(shape: &po::Shape, bounds: Rect, over: &BezPath, rule: FillRule) -> bool {
    let outline = filled_outline(&shape.path);
    TESTED_LEVELS.into_iter().any(|at| {
        let y = bounds.y0 + at * bounds.height();
        let level = Line::new((bounds.x0 - 1.0, y), (bounds.x1 + 1.0, y));
        let hits = outline.segments().flat_map(|s| s.intersect_line(level));
        let mut crossings: Vec<f64> = hits.map(|hit| level.eval(hit.line_t).x).collect();
        crossings.sort_unstable_by(f64::total_cmp);
        let wide = crossings.windows(2).filter(|w| w[1] - w[0] > 4.0 * THIN);
        wide.take(TESTED_PLACES).any(|w| {
            let place = Rect::from_center_size(((w[0] + w[1]) / 2.0, y), (2.0 * THIN, 2.0 * THIN));
            encloses(over, rule, place) == Some(false) && encloses(&outline, shape.rule, place) == Some(true)
        })
    })
}

/// Whether `path` is an upright rectangle: one contour of four anchors with straight sides that fills
/// its bounds.
pub(super) fn is_box(path: &PathData) -> bool {
    let [sp] = path.subpaths.as_slice() else { return false };
    if sp.anchors.len() != 4 {
        return false;
    }
    let area = path.bounds().map_or(0.0, |b| b.area());
    // The handles of a straight side lie on it.
    let upright = |from: usize, to: usize| {
        let (a, b) = (&sp.anchors[from], &sp.anchors[to]);
        let side = Rect::from_points(a.p, b.p);
        let on_side = |p: Point| side.x0 <= p.x && p.x <= side.x1 && side.y0 <= p.y && p.y <= side.y1;
        side.width().min(side.height()) <= 1e-9 * side.width().max(side.height()) && on_side(a.h_out) && on_side(b.h_in)
    };
    area > 0.0 && (sp.signed_area().abs() - area).abs() <= 1e-9 * area && (0..4).all(|i| upright(i, (i + 1) % 4))
}

/// How many rectangles [`Builder::silhouette`] compares each shape with.
const BACKGROUNDS: usize = 8;

/// The precision for resolving silhouette outlines and intersecting them with clipping paths.
/// It preserves hairlines that the default precision would drop.
const THIN: f64 = 1e-4;

/// An area as non-zero contours, the outer ones clockwise and holes the other way, so that no point
/// has a negative winding.
pub(super) struct Outline {
    pub(super) path: PathData,
    /// `false` when the area can take in gaps of what it stands for.
    exact: bool,
}

/// The anchor budget for [`clip_contours`] to measure, sweep, and generate contours for one
/// clipping path.
const CLIP_WORK: usize = 1 << 22;

/// Clips each contour of `path` ([`Outline`]) against the mask contours that meet the path's bounds.
/// Uses the mask's fill rule, then clips against each contour of its outline if that is refused.
/// The windings of the pieces add up to the product of the two outlines' windings, so holes stay open.
/// Returns an empty exact outline when no mask contour meets the path, or `None` when a piece is
/// refused or takes more than [`CLIP_WORK`].
fn clip_by_contours(path: &PathData, mask: &PathData, rule: FillRule) -> Option<Outline> {
    let (mut clipped, holes) = clipped_pieces(path, mask, rule, None)?;
    if holes {
        // An outer piece and the piece of its hole can share an edge along the mask. Growing the
        // clip would open a strip between them, so the pieces are joined where they can be.
        match po::try_unite_all_with(&[(&clipped.path, FillRule::NonZero)], THIN) {
            Ok(p) => clipped.path = clockwise(p),
            Err(_) => clipped.exact = false,
        }
    }
    Some(clipped)
}

/// The most pairs of overlapping edges ([`overlaps_within`]) in one sweep that finds where art shows.
/// A path operation takes far more, but a sweep of millions of crossings takes minutes.
pub(super) const MAX_SHOWN_PAIRS: usize = 1 << 16;

/// [`clip_by_contours`] for finding where art shows: `mask` is not resolved as a whole when that
/// takes more than [`MAX_SHOWN_PAIRS`], and pieces that share an edge are not joined. The area can
/// then take in gaps of `mask`.
pub(super) fn clip_shown(path: &PathData, mask: &PathData, rule: FillRule) -> Option<PathData> {
    clipped_pieces(path, mask, rule, Some(MAX_SHOWN_PAIRS)).map(|(clipped, _)| clipped.path)
}

/// The pieces of [`clip_by_contours`] before they are joined, and whether some of them can be holes.
/// With `most`, the sweeps of the whole mask take at most that many pairs of overlapping edges
/// together, and a mask with more is covered by its contours ([`cover_by_contours`]).
fn clipped_pieces(path: &PathData, mask: &PathData, rule: FillRule, most: Option<usize>) -> Option<(Outline, bool)> {
    let nothing = || Some((Outline { path: PathData::default(), exact: true }, false));
    let Some(bounds) = path.bounds() else { return nothing() };
    let near = contours_in_bounds(mask, bounds);
    let mask = near.as_ref().unwrap_or(mask);
    if mask.is_empty() {
        return nothing();
    }
    let is_hole = |sp: &SubPath| sp.signed_area() < 0.0;
    let holes = path.subpaths.iter().any(is_hole);
    // Each contour of `path` takes a sweep of the whole mask, and resolving the mask takes one.
    let (clips_whole, resolves) = most.map_or((true, true), |most| {
        let pairs = overlaps_within(mask, most);
        (pairs.is_some_and(|pairs| pairs.saturating_mul(path.subpaths.len()) <= most), pairs.is_some())
    });
    if clips_whole && let Ok(path) = clip_contours(path, mask, rule, &mut { CLIP_WORK }) {
        return Some((Outline { path, exact: true }, holes));
    }
    let mask = if resolves { clockwise_outline(mask, rule) } else { cover_by_contours(mask, rule) };
    if mask.path.is_empty() {
        return None;
    }
    let holes = holes || mask.path.subpaths.iter().any(is_hole);
    let mut work = CLIP_WORK;
    let mut out = PathData::default();
    for sp in mask.path.subpaths {
        let hole = is_hole(&sp);
        let mut inside = clip_contours(path, &PathData::single(sp), FillRule::NonZero, &mut work).ok()?;
        if hole {
            inside.reverse();
        }
        out.subpaths.extend(inside.subpaths);
    }
    Some((Outline { path: out, exact: mask.exact }, holes))
}

/// The most boxes that [`overlaps_within`] compares.
const MAX_COMPARED: usize = 1 << 24;

/// The pairs of edges of `path`, closed for a fill, whose boxes overlap or touch, which is the most
/// places where they cross but for curves that cross more than once. `None` for more than `most`,
/// and when counting them takes more than [`MAX_COMPARED`].
pub(super) fn overlaps_within(path: &PathData, most: usize) -> Option<usize> {
    let hull = |c: craft_geom::CubicBez| Rect::from_points(c.p0, c.p3).union_pt(c.p1).union_pt(c.p2);
    let closed = path.subpaths.iter().map(SubPath::closed_for_fill);
    let mut boxes: Vec<Rect> = closed.flat_map(|sp| (0..sp.segment_count()).map(|i| hull(sp.segment(i))).collect::<Vec<_>>()).collect();
    // Going across the shorter sides of the boxes keeps few of them open at a time.
    if boxes.iter().map(Rect::width).sum::<f64>() > boxes.iter().map(Rect::height).sum::<f64>() {
        for b in &mut boxes {
            *b = Rect::new(b.y0, b.x0, b.y1, b.x1);
        }
    }
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let (mut open, mut overlaps, mut compared): (Vec<Rect>, usize, usize) = (vec![], 0, 0);
    for b in boxes {
        compared += open.len();
        open.retain(|o| o.x1 >= b.x0);
        overlaps += open.iter().filter(|o| o.y0 <= b.y1 && b.y0 <= o.y1).count();
        if overlaps > most || compared > MAX_COMPARED {
            return None;
        }
        open.push(b);
    }
    Some(overlaps)
}

#[cfg(test)]
thread_local! {
    /// The pairs of overlapping edges in the intersections that [`intersect`] made on this thread,
    /// `None` while nothing counts them ([`swept_pairs`]).
    static SWEPT_PAIRS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// What `find` returns, and how many pairs of overlapping edges the intersections it makes sweep.
#[cfg(test)]
pub(super) fn swept_pairs<T>(find: impl FnOnce() -> T) -> (T, usize) {
    SWEPT_PAIRS.set(Some(0));
    let found = find();
    (found, SWEPT_PAIRS.take().unwrap())
}

/// The part of `a` inside `b`, each filled by its rule.
pub(super) fn intersect(a: (&PathData, FillRule), b: (&PathData, FillRule), precision: f64) -> Result<PathData, po::PathOpsError> {
    let inside = po::try_boolean(a.0, a.1, b.0, b.1, po::BoolOp::Intersect, precision);
    #[cfg(test)]
    if inside.is_ok()
        && let Some(swept) = SWEPT_PAIRS.get()
    {
        let both = PathData::new(a.0.subpaths.iter().chain(&b.0.subpaths).cloned().collect());
        SWEPT_PAIRS.set(Some(swept + overlaps_within(&both, MAX_COMPARED).unwrap_or(MAX_COMPARED)));
    }
    inside
}

/// Each contour of outline `path` inside `mask`, running the way it does in `path`. Takes the
/// anchors it measures, sweeps, and generates from `work` and fails when the budget runs out.
/// A canceled operation leaves contours out.
fn clip_contours(path: &PathData, mask: &PathData, rule: FillRule, work: &mut usize) -> Result<PathData, po::PathOpsError> {
    let mut out = PathData::default();
    let Some(within) = mask.bounds() else { return Ok(out) };
    let anchors = mask.anchor_count();
    for sp in &path.subpaths {
        if vectorcraft_doc::cancel::is_cancelled() {
            break;
        }
        let hole = sp.signed_area() < 0.0;
        // Measuring the contour counts too: most of them can lie away from the mask.
        *work = work.checked_sub(sp.anchors.len()).ok_or(po::PathOpsError::TooComplex)?;
        let one = PathData::single(sp.clone());
        if one.bounds().is_none_or(|b| b.intersect(within).area() <= 0.0) {
            continue;
        }
        // A sweep of a few anchors costs about as much as one of 16.
        *work = work.checked_sub(anchors + 16).ok_or(po::PathOpsError::TooComplex)?;
        let mut inside = clockwise(intersect((&one, FillRule::NonZero), (mask, rule), THIN)?);
        *work = work.checked_sub(inside.anchor_count()).ok_or(po::PathOpsError::TooComplex)?;
        if hole {
            inside.reverse();
        }
        out.subpaths.extend(inside.subpaths);
    }
    Ok(out)
}

/// `path` running clockwise by its total area: outlines that all do add up under the non-zero rule
/// where they overlap, and none cancels another.
fn clockwise(mut path: PathData) -> PathData {
    if path.subpaths.iter().map(|sp| sp.signed_area()).sum::<f64>() < 0.0 {
        path.reverse();
    }
    path
}

/// The clip grown by `by` with `join` at its corners, offsetting contours separately when the whole
/// path cannot be offset. Keeps contours whose offsets fail, drops holes that close, and returns the
/// clip if nothing remains. A canceled operation leaves contours out.
pub(super) fn grown_clip(clip: PathData, by: f64, join: po::Join) -> PathData {
    if let Ok(grown) = po::try_offset_path(&clip, by, join, 4.0)
        && !grown.is_empty()
    {
        return grown;
    }
    let mut out = PathData::default();
    for sp in clockwise(clip.clone()).subpaths {
        if vectorcraft_doc::cancel::is_cancelled() {
            break;
        }
        let hole = sp.signed_area() < 0.0;
        let mut one = PathData::single(sp);
        if hole {
            one.reverse();
        }
        let mut grown = match po::try_offset_path(&one, if hole { -by } else { by }, join, 4.0) {
            Ok(p) if hole || !p.is_empty() => clockwise(p),
            _ => one,
        };
        if hole {
            grown.reverse();
        }
        out.subpaths.extend(grown.subpaths);
    }
    if out.is_empty() { clip } else { out }
}

/// Whether `n` holds an object that erases art under it in `n` where the object paints nothing
/// ([`erases_inside`]): `Some(true)` for one that does so wherever `n` is, `Some(false)` for one that
/// does so only when `n` is in a knockout group.
fn clear_inside(n: &Node) -> Option<bool> {
    if erases_inside(n, false) { Some(true) } else { erases_inside(n, true).then_some(false) }
}

/// Whether a member of a knockout group in `n`, or of `n`, erases art under it where the member paints
/// nothing: one at 0% opacity, one with an active opacity mask, or a piece of a mesh-warped image over
/// other art. `around` is whether `n` is in a knockout group. Only the order of the members counts,
/// not where they lie.
fn erases_inside(n: &Node, around: bool) -> bool {
    if n.children().is_none() || matches!(n.kind, NodeKind::Compound { .. }) {
        return false;
    }
    let clip = n.clipping_path();
    let members: Vec<Arc<Node>> = super::analysis::members_beside_clip(n).cloned().collect();
    if !n.knockout.resolve(around) {
        return members.iter().any(|c| c.visible && c.opacity > 0.0 && erases_inside(c, false));
    }
    // The paint of the container, and copies of the members that a Repeat, a blend or an envelope makes,
    // can lie under each member.
    let copies = !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    let painted = copies || n.appearance.paints_members() || clip.is_some_and(|c| c.clip_paint().fill.is_some());
    let mut art_below = painted;
    let mut below = PieceBackdrop { other_art: painted, image: None };
    Node::knockout_elements(&members).into_iter().any(|c| {
        let piece = warp_piece_key(c);
        let gives_gaps = c.opacity <= 0.0 || (piece.is_none() && masked(c));
        let erases = below.erased_by(piece) || (gives_gaps && art_below);
        let paints = c.opacity > 0.0;
        art_below |= paints;
        (erases && !c.knockout_shape) || (paints && erases_inside(c, true))
    })
}

/// The key of the image that `n` is a piece of, when `n` is a piece of a mesh-warped image: its knockout
/// shape is all of its outline ([`Node::knockout_outline`]), clear pixels included.
fn warp_piece_key(n: &Node) -> Option<&str> {
    n.knockout_outline()?;
    match n.warp_piece_image().map(|image| &image.kind) {
        Some(NodeKind::Image(image)) => Some(image.key.as_str()),
        _ => Some(""),
    }
}

/// The elements of a knockout group below a piece of a mesh-warped image. Pieces of one image draw the
/// same pixels where they overlap, so a piece erases other art only.
#[derive(Default)]
struct PieceBackdrop<'a> {
    /// It holds an element that is no piece, or pieces of more than one image.
    other_art: bool,
    /// The key of the image of the last piece.
    image: Option<&'a str>,
}

impl<'a> PieceBackdrop<'a> {
    /// Adds the next element, given by [`warp_piece_key`]. Returns whether it is a piece over other art.
    fn erased_by(&mut self, piece: Option<&'a str>) -> bool {
        self.other_art |= piece.is_none() || self.image.is_some_and(|image| piece != Some(image));
        self.image = piece.or(self.image);
        piece.is_some() && self.other_art
    }
}

/// Whether `g` can paint nothing in places: it has a stop or a freeform point at 0% opacity, or none
/// at all, or it clears where it is paper white ([`GradientPaint::clears_paper`]).
fn fades_out(g: &GradientPaint) -> bool {
    if g.clears_paper() {
        return true;
    }
    match &g.freeform {
        Some(f) if g.gradient.kind == GradientKind::Freeform => f.points.is_empty() || f.points.iter().any(|p| p.opacity <= 0.0),
        _ => g.gradient.stops.is_empty() || g.gradient.stops.iter().any(|s| s.opacity <= 0.0),
    }
}

/// The most corners an outline of an image's painted pixels ([`painted_outline`]) can have.
pub(super) const OUTLINE_CORNERS: usize = 1 << 19;

/// The outline of the pixels set in `mask` (rows of `width`), as non-zero contours along the pixels'
/// edges with the holes running the other way. Pixel (0, 0) starts at `origin` and pixels are
/// `size` wide. Empty when no pixel is set, `None` when the outline has more than `limit` corners or
/// the operation is canceled.
pub(super) fn painted_outline(mask: &[bool], width: usize, origin: Point, size: f64, limit: usize) -> Option<PathData> {
    let height = mask.len().checked_div(width).unwrap_or(0);
    let set = |x: usize, y: usize| (1..=width).contains(&x) && (1..=height).contains(&y) && mask[(y - 1) * width + x - 1];
    // Counted before tracing, so that a mask of scattered pixels does not make its contours first.
    let mut corners = 0;
    for y in 0..=height {
        for x in 0..=width {
            let (nw, ne, sw, se) = (set(x, y), set(x + 1, y), set(x, y + 1), set(x + 1, y + 1));
            corners += match [nw, ne, sw, se].into_iter().filter(|s| *s).count() {
                1 | 3 => 1,
                // Two pixels that touch only at this point.
                2 if nw == se => 2,
                _ => 0,
            };
        }
        if corners > limit || vectorcraft_doc::cancel::is_cancelled() {
            return None;
        }
    }
    let contour = |l: vectorcraft_trace::Loop| {
        let points: Vec<Point> = l.pts.iter().map(|&(x, y)| Point::new(origin.x + f64::from(x) * size, origin.y + f64::from(y) * size)).collect();
        SubPath::polyline(&points, true)
    };
    let components = vectorcraft_trace::trace_mask(mask, width, height);
    Some(PathData::new(components.into_iter().flat_map(|c| std::iter::once(c.outer).chain(c.holes)).map(contour).collect()))
}

/// Whether `resolved`, the area contour `sp` covers, shows that `sp` does not cross itself: it is
/// one contour through the anchors of `sp` alone, all of them, and has the area `sp` winds around.
/// A contour with a needless anchor, which resolving leaves out, does not count as simple.
fn is_simple(sp: &SubPath, resolved: &PathData) -> bool {
    let [outline] = resolved.subpaths.as_slice() else { return false };
    if outline.anchors.len() != sp.anchors.len() {
        return false;
    }
    let key = |a: &craft_geom::Anchor| ((a.p.x * 1e5).round() as i64, (a.p.y * 1e5).round() as i64);
    let own: HashSet<_> = sp.anchors.iter().map(key).collect();
    let (wound, covered) = (sp.signed_area().abs(), outline.signed_area().abs());
    outline.anchors.iter().all(|a| own.contains(&key(a))) && (wound - covered).abs() <= 1e-6 * (1.0 + covered)
}

/// The area `path` fills by `rule`, as closed non-zero contours, the outer ones clockwise. A path
/// that crosses itself too often to resolve is covered by its subpaths ([`cover_by_contours`]).
/// Empty for a path without an area at [`THIN`] precision or with a coordinate that isn't finite.
fn clockwise_outline(path: &PathData, rule: FillRule) -> Outline {
    match po::try_unite_all_with(&[(path, rule)], THIN) {
        Ok(p) => Outline { path: clockwise(p), exact: true },
        Err(po::PathOpsError::NonFinite) => Outline { path: PathData::default(), exact: true },
        Err(_) => cover_by_contours(path, rule),
    }
}

/// The area `path` fills by `rule`, covered by its subpaths, each resolved on its own (holes are
/// filled). A subpath that cannot be resolved is covered by its bounds. A canceled operation leaves
/// subpaths out.
fn cover_by_contours(path: &PathData, rule: FillRule) -> Outline {
    // Under the non-zero rule, simple contours that all run the same way cancel nowhere: together
    // they cover what the path fills.
    let (mut left, mut right) = (false, false);
    let mut exact = rule == FillRule::NonZero;
    let mut out = PathData::default();
    for sp in &path.subpaths {
        if vectorcraft_doc::cancel::is_cancelled() {
            break;
        }
        let one = PathData::single(sp.closed_for_fill());
        let cover = match po::try_unite_all_with(&[(&one, FillRule::NonZero)], THIN) {
            Ok(p) => {
                let signed = one.subpaths[0].signed_area();
                exact &= p.is_empty() || is_simple(&one.subpaths[0], &p);
                left |= signed < 0.0;
                right |= signed > 0.0;
                Some(p)
            }
            Err(_) => {
                exact = false;
                one.bounds().map(shapes::rectangle)
            }
        };
        out.subpaths.extend(cover.into_iter().flat_map(|p| clockwise(p).subpaths));
    }
    Outline { path: out, exact: exact && !(left && right) }
}

/// Keeps contours whose bounds overlap `bounds` with positive area. Returns `None` if all overlap.
pub(super) fn contours_in_bounds(path: &PathData, bounds: Rect) -> Option<PathData> {
    let meets = |sp: &&SubPath| PathData::single((*sp).clone()).bounds().is_some_and(|b| b.intersect(bounds).area() > 0.0);
    let near: Vec<SubPath> = path.subpaths.iter().filter(meets).cloned().collect();
    (near.len() < path.subpaths.len()).then(|| PathData::new(near))
}

/// Outlines `path` for a clip with `bounds`. When the whole outline can take in gaps, retries with
/// the contours whose bounds overlap the clip, using the same fill rule.
fn outline_for_clip(path: &PathData, rule: FillRule, bounds: Option<Rect>) -> Outline {
    let whole = clockwise_outline(path, rule);
    let Some(bounds) = bounds.filter(|_| !whole.exact) else { return whole };
    contours_in_bounds(path, bounds).map_or(whole, |near| clockwise_outline(&near, rule))
}

/// A straight (not premultiplied) RGBA colour in 0..=1.
pub(super) type Px = [f32; 4];

pub(super) const CLEAR: Px = [0.0; 4];

pub const WHITE: Px = [1.0; 4];

/// `list` without those that `left_out` holds for, which are the first ones. It looks at few when they
/// are few, however long the list is.
fn without_first<T>(list: &[T], left_out: impl Fn(&T) -> bool) -> &[T] {
    let mut end = 1;
    while list.get(end - 1).is_some_and(&left_out) {
        end *= 2;
    }
    // The one before `end / 2` is left out, and the one before `end` isn't, if there is one.
    let from = end / 2;
    let within = list.get(from..end.min(list.len())).unwrap_or_default();
    list.get(from + within.partition_point(left_out)..).unwrap_or_default()
}

/// Those of `elems`, the members of one group, that have one of the shapes `sources` (ascending), in
/// paint order. The others draw nothing in the region that these cover. Long runs of the others are
/// skipped without looking at each one. This needs the members in the order one [`Builder`] made them:
/// their ranges of shapes then ascend and do not overlap.
fn in_region<'a>(elems: &'a [Elem], sources: &[usize]) -> impl Iterator<Item = &'a Elem> {
    let (mut rest, mut sources) = (elems, sources);
    std::iter::from_fn(move || {
        loop {
            let start = rest.first()?.shapes.start;
            sources = without_first(sources, |s| *s < start);
            let source = *sources.first()?;
            rest = without_first(rest, |e| e.shapes.end <= source);
            let (e, later) = rest.split_first()?;
            if e.shapes.contains(&source) {
                rest = later;
                return Some(e);
            }
        }
    })
}

/// Whether the visible paints in a region composite smoothly along a gradient.
pub(super) fn smooth_region(elems: &[Elem], sources: &[usize]) -> bool {
    fn stack(elems: &[Elem], sources: &[usize]) -> Option<(bool, bool)> {
        let inside = |shape| sources.binary_search(&shape).is_ok();
        let mut result: Option<(bool, bool)> = None;
        for e in in_region(elems, sources).filter(|e| e.opacity > 0.0) {
            let (safe, opaque) = match &e.body {
                Body::Fills { shape, fills } if inside(*shape) => {
                    fills.iter().filter(|f| f.opacity > 0.0).fold((true, false), |(safe, opaque), f| {
                        // The colors under an overprint show in the inks it doesn't have.
                        let covers = f.covers() && !f.leaves_inks;
                        (smooth(f.blend) && (covers || safe), opaque || covers)
                    })
                }
                Body::Group { clip, children } if clip.is_none_or(inside) => {
                    let Some(got) = stack(children, sources) else { continue };
                    got
                }
                _ => continue,
            };
            let safe = safe && smooth(e.blend);
            let covers = opaque && e.knockout != Knockout::On && e.opacity >= 1.0 && e.blend == BlendMode::Normal;
            result = Some(match result {
                Some((prior_safe, prior_opaque)) => (safe && (covers || prior_safe), covers || prior_opaque),
                None => (safe, covers),
            });
        }
        result
    }
    stack(elems, sources).is_none_or(|(safe, _)| safe)
}

/// What fills show in a region ([`Builder::shown_fills`]).
#[derive(Clone, Copy)]
pub(super) struct ShownFills {
    /// A see-through or blended fill, or one in a see-through or blended object, shows.
    pub(super) blended: bool,
    /// Art at 0% opacity in a knockout group erases fills.
    pub(super) erased: bool,
    /// How many of the fills that show print a spot ink.
    pub(super) spots: usize,
    /// Nothing under them shows.
    covers: bool,
}

impl ShownFills {
    fn over(self, under: Self) -> Self {
        if self.covers {
            return self;
        }
        let (blended, erased) = (self.blended || under.blended, self.erased || under.erased);
        Self { blended, erased, spots: self.spots + under.spots, covers: under.covers }
    }
}

/// The elements of a knockout group in paint order, through neutral groups: with `sources`, those in the
/// region that these shapes cover ([`in_region`]).
fn knockout_elements<'a>(children: &'a [Elem], sources: Option<&[usize]>) -> Vec<&'a Elem> {
    fn push<'a>(children: &'a [Elem], sources: Option<&[usize]>, out: &mut Vec<&'a Elem>) {
        let add = |c: &'a Elem| match &c.body {
            Body::Group { children, .. } if c.pass_through => push(children, sources, out),
            _ => out.push(c),
        };
        match sources {
            Some(sources) => in_region(children, sources).for_each(add),
            None => children.iter().for_each(add),
        }
    }
    let mut elements = vec![];
    push(children, sources, &mut elements);
    elements
}

impl Builder<'_> {
    /// What the fills in `elems` show in the region that `sources` cover (ascending). `None` without a
    /// fill there.
    pub(super) fn shown_fills(&self, elems: &[Elem], sources: &[usize]) -> Option<ShownFills> {
        self.fills_shown(elems, sources, false)
    }

    /// [`Self::shown_fills`] of the members of a group, a knockout group or not.
    fn fills_shown(&self, elems: &[Elem], sources: &[usize], knockout: bool) -> Option<ShownFills> {
        if knockout {
            self.stack_fills(knockout_elements(elems, Some(sources)), sources, true)
        } else {
            self.stack_fills(in_region(elems, sources), sources, false)
        }
    }

    /// What shows as each element in paint order draws or erases fills.
    fn stack_fills<'a>(&self, elems: impl IntoIterator<Item = &'a Elem>, sources: &[usize], knockout: bool) -> Option<ShownFills> {
        let inside = |shape| sources.binary_search(&shape).is_ok();
        let mut result: Option<ShownFills> = None;
        for e in elems.into_iter().filter(|e| e.opacity > 0.0 || knockout) {
            if e.opacity <= 0.0 {
                if let Some(under) = &mut result
                    && !e.knockout_shape
                    && Composer::new(sources).knockout_coverage(e) > 0.0
                {
                    (under.erased, under.covers) = (true, false);
                }
                continue;
            }
            let drawn = match &e.body {
                Body::Fills { shape, fills } if inside(*shape) => {
                    let fills = fills.iter().filter(|f| f.opacity > 0.0).map(|f| {
                        let opaque = f.covers();
                        let spots = usize::from(self.is_spot(&f.paint));
                        ShownFills { blended: !opaque, erased: false, spots, covers: opaque && !f.overprint }
                    });
                    fills.reduce(|under, over| over.over(under))
                }
                Body::Group { clip, children } if clip.is_none_or(inside) => self.fills_shown(children, sources, e.knockout.resolve(knockout)),
                _ => None,
            };
            let Some(mut drawn) = drawn else { continue };
            if e.opacity < 1.0 || e.blend != BlendMode::Normal {
                (drawn.blended, drawn.covers) = (true, false);
            }
            result = Some(result.map_or(drawn, |under| drawn.over(under)));
        }
        result
    }
}

/// Less of an ink than this, of 1, is a rounding error in a color that has none of it.
const NO_TRACE: f32 = 1e-5;

fn premul(p: Px) -> Px {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

fn unpremul(q: Px) -> Px {
    if q[3] <= 0.0 { CLEAR } else { [q[0] / q[3], q[1] / q[3], q[2] / q[3], q[3].min(1.0)] }
}

/// The first [`Composer::plane`] of the process inks alone.
pub(super) const PROCESS_PLANE: usize = 2;

/// The [`Composer::plane`] of a plate that only Registration prints on.
pub(super) const REGISTRATION_PLANE: usize = 4;

/// The [`Composer::plane`] of a plate that every ink prints on, but Registration.
pub(super) const BESIDE_PLANE: usize = 5;

/// The [`Composer::plane`] of the first of [`SpotInks::names`].
pub(super) const SPOT_PLANE: usize = 6;

/// Composites a solid or gradient region as the renderer composites pixels, with transparency,
/// non-isolated, knockout and clip groups. Gradient colors are sampled at [`Composer::along`].
pub(super) struct Composer<'a> {
    /// Arrangement shapes covering the region, ascending.
    pub(super) sources: &'a [usize],
    /// The last solid or sampled gradient fill composited.
    pub(super) top: Option<&'a Fill>,
    /// What composites: the fills' [`Fill::planes`] as they show (0 and 1), the same planes of their
    /// process inks alone ([`PROCESS_PLANE`] and the one after it), or how much paper they leave bare,
    /// as a gray: with their Registration alone ([`REGISTRATION_PLANE`]), without it
    /// ([`BESIDE_PLANE`]), or from [`SPOT_PLANE`] on with each kept spot ink.
    pub(super) plane: usize,
    /// The place along its stops (0..1) at which a gradient fill composites.
    pub(super) along: Option<f32>,
    /// A gradient fill was composited without [`Self::along`]: the color is not the region's.
    pub(super) unsampled: bool,
    /// Objects drawn more than once (knockout elements, and groups that blend with their backdrop)
    /// that hold what is being drawn.
    repeats: u32,
    /// What groups in such objects draw over nothing, during one [`Self::eval`].
    alone: HashMap<AloneKey, (Px, Option<&'a Fill>)>,
    /// How many times the contents of a group were composited.
    #[cfg(test)]
    groups_drawn: usize,
    /// How many times an object was drawn.
    #[cfg(test)]
    elems_drawn: usize,
}

/// A group drawn over nothing: the group, whether its children knock each other out, and whether
/// it is drawn inside a layer.
type AloneKey = (*const Elem, bool, bool);

impl<'a> Composer<'a> {
    /// A composer of the region `sources` cover, at no place along a gradient.
    pub(super) fn new(sources: &'a [usize]) -> Self {
        Composer {
            sources,
            top: None,
            plane: 0,
            along: None,
            unsampled: false,
            repeats: 0,
            alone: HashMap::new(),
            #[cfg(test)]
            groups_drawn: 0,
            #[cfg(test)]
            elems_drawn: 0,
        }
    }

    /// The color fill `f` composites (in [`Self::plane`]) and its opacity.
    fn color(&mut self, f: &Fill) -> ([f32; 3], f32) {
        // A fill without plates of its own shows its process inks, and no spot ink.
        let own = f.plates.as_deref().filter(|_| self.plane >= PROCESS_PLANE);
        let (planes, ramp) = own.map_or((&f.planes, &f.ramp), |p| (&p.process, &p.process_ramp));
        let k = self.plane % 2;
        let (color, opacity) = match (ramp, self.along) {
            (Some(r), Some(t)) => {
                let [x, y, z, a] = r[k].at(t);
                ([x, y, z], f.opacity * a)
            }
            _ => {
                self.unsampled |= f.ramp.is_some();
                (planes[k], f.opacity)
            }
        };
        let ink = match self.plane {
            ..REGISTRATION_PLANE => return (color, opacity),
            REGISTRATION_PLANE => own.map_or(0.0, |p| p.registered(self.along)),
            BESIDE_PLANE => f.beside_registration(self.along),
            spot => own.map_or(0.0, |p| p.tint(spot - SPOT_PLANE, self.along)),
        };
        ([1.0 - ink; 3], opacity)
    }

    fn inside(&self, shape: usize) -> bool {
        self.sources.binary_search(&shape).is_ok()
    }

    /// `elems` composited over `start`. They are in paint order and made by one [`Builder`] in that order,
    /// so that their shapes ascend: [`in_region`] finds those that [`Self::sources`] cover by them.
    pub(super) fn eval(&mut self, elems: &'a [Elem], start: Px) -> Px {
        self.alone.clear();
        in_region(elems, self.sources).fold(start, |acc, e| self.draw(e, acc, false, false, false))
    }

    /// `e` drawn over backdrop `b` inside a group that knocks out when `enclosing`. `as_shape`
    /// draws it as its knockout shape (full object opacity); `nested` is drawing inside a layer,
    /// where a non-isolated group can't copy its backdrop and is drawn isolated.
    fn draw(&mut self, e: &'a Elem, b: Px, enclosing: bool, as_shape: bool, nested: bool) -> Px {
        #[cfg(test)]
        {
            self.elems_drawn += 1;
        }
        let opacity = if as_shape { 1.0 } else { e.opacity };
        let ko = matches!(e.body, Body::Group { .. }) && e.knockout.resolve(enclosing);
        if opacity >= 1.0 && e.blend == BlendMode::Normal && !e.isolate && !ko {
            return self.content(e, b, ko, None, nested);
        }
        if e.blends && !e.isolate && !nested {
            // Drawn over a copy of the backdrop, so blending inside reaches it.
            if e.blend == BlendMode::Normal {
                let (pb, pc) = (premul(b), premul(self.content(e, b, ko, Some(b), false)));
                return unpremul([0, 1, 2, 3].map(|i| pb[i] + (pc[i] - pb[i]) * opacity));
            }
            // The group's own colour: the backdrop's share taken out by the group's coverage.
            self.repeats += 1;
            let c = self.content(e, b, ko, Some(b), false);
            let (pc, pa, pb) = (premul(c), premul(self.content(e, CLEAR, ko, None, false)), premul(b));
            self.repeats -= 1;
            let keep = 1.0 - pa[3];
            let g = [0, 1, 2].map(|i| (pc[i] - keep * pb[i]).clamp(0.0, pa[3]));
            let g = unpremul([g[0], g[1], g[2], pa[3]]);
            return composite(e.blend, b, [g[0], g[1], g[2], g[3] * opacity]);
        }
        let inner_nested = !(e.blends && (e.isolate || !nested));
        let g = self.content(e, CLEAR, ko, None, inner_nested);
        composite(e.blend, b, [g[0], g[1], g[2], g[3] * opacity])
    }

    /// What `e` draws over `b` inside its group (`ko`: its children knock each other out, against
    /// `backdrop` when the group was drawn over a copy of it). A group in an object drawn more than
    /// once composites over nothing once: composited again each time, groups nested in each other
    /// would cost 2ⁿ.
    fn content(&mut self, e: &'a Elem, b: Px, ko: bool, backdrop: Option<Px>, nested: bool) -> Px {
        if self.repeats == 0 || !matches!(e.body, Body::Group { .. }) || b != CLEAR || backdrop.is_some() {
            return self.content_over(e, b, ko, backdrop, nested);
        }
        let key = (std::ptr::from_ref(e), ko, nested);
        if let Some(&(px, top)) = self.alone.get(&key) {
            self.top = top.or(self.top);
            return px;
        }
        let outer = self.top.take();
        let px = self.content_over(e, b, ko, backdrop, nested);
        self.alone.insert(key, (px, self.top));
        self.top = self.top.or(outer);
        px
    }

    /// [`Self::content`], composited anew.
    fn content_over(&mut self, e: &'a Elem, b: Px, ko: bool, backdrop: Option<Px>, nested: bool) -> Px {
        #[cfg(test)]
        {
            self.groups_drawn += usize::from(matches!(e.body, Body::Group { .. }));
        }
        match &e.body {
            Body::Fills { shape, fills } if self.inside(*shape) => fills.iter().fold(b, |acc, f| {
                self.top = Some(f);
                let ([mut r, mut g, mut b], a) = self.color(f);
                if f.leaves_inks {
                    // A channel at 1 is an ink it has none of: it prints as much of it as is there, over
                    // the paper that see-through art below lets through.
                    for (ink, below) in [&mut r, &mut g, &mut b].into_iter().zip(acc) {
                        *ink = if *ink >= 1.0 - NO_TRACE { 1.0 - acc[3] * (1.0 - below) } else { *ink };
                    }
                }
                composite(f.blend, acc, [r, g, b, a])
            }),
            Body::Group { clip, children } if clip.is_none_or(|c| self.inside(c)) => {
                if ko {
                    self.knockout(children, b, backdrop)
                } else {
                    in_region(children, self.sources).fold(b, |acc, c| self.draw(c, acc, false, false, nested))
                }
            }
            _ => b,
        }
    }

    /// How much of the region a knockout element erases.
    fn knockout_coverage(&mut self, e: &'a Elem) -> f32 {
        self.draw(e, CLEAR, true, !e.knockout_shape, true)[3]
    }

    /// The children of a knockout group over `b`: each first erases what the ones below it drew
    /// by its knockout shape, then adds itself composited against the group's backdrop.
    fn knockout(&mut self, children: &'a [Elem], b: Px, backdrop: Option<Px>) -> Px {
        let mut acc = premul(b);
        self.repeats += 1;
        for c in knockout_elements(children, Some(self.sources)) {
            let s = self.knockout_coverage(c);
            let own = match backdrop {
                Some(b0) => {
                    let (over, back) = (premul(self.draw(c, b0, true, false, true)), premul(b0));
                    let alpha = (over[3] - (1.0 - s) * back[3]).max(0.0);
                    let rgb = [0, 1, 2].map(|i| (over[i] - (1.0 - s) * back[i]).clamp(0.0, alpha));
                    [rgb[0], rgb[1], rgb[2], alpha]
                }
                None => premul(self.draw(c, CLEAR, true, false, true)),
            };
            acc = [0, 1, 2, 3].map(|i| acc[i] * (1.0 - s) + own[i]);
        }
        self.repeats -= 1;
        unpremul(acc)
    }
}

#[cfg(test)]
mod ramp_tests {
    use super::*;
    use vectorcraft_color::{Gradient, GradientStop};

    #[test]
    fn gradient_warning_footprints_keep_stroke_holes_and_conservative_brush_bounds() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0));
        let mut node = Node::path(super::super::NodeId(1), path, super::super::Appearance::basic(Paint::None, gradient, 10.0));
        let interior = [Rect::new(110.0, 110.0, 190.0, 190.0)];
        let inside = |n: &Node| crate::replaced::shown_on(&gradient_paths(n, Default::default()), Some(&interior), usize::MAX);
        assert!(!inside(&node));
        let mut ring = shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0));
        ring.subpaths.extend(shapes::rectangle(Rect::new(100.0, 100.0, 900.0, 900.0)).subpaths);
        let mut fill = Node::path(
            super::super::NodeId(2),
            ring,
            super::super::Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))), Paint::None, 0.0),
        );
        if let NodeKind::Path { rule, .. } = &mut fill.kind {
            *rule = FillRule::EvenOdd;
        }
        assert!(!inside(&fill), "gradient fills retain their holes too");
        for item in &mut node.appearance.items {
            if let super::super::AppearanceItem::Stroke(st) = item {
                st.brush = Some("warning-bounds".into());
            }
        }
        assert!(inside(&node), "unexpanded brush art keeps conservative bounds");
        for item in &mut node.appearance.items {
            if let super::super::AppearanceItem::Stroke(st) = item {
                st.width = 0.0;
            }
        }
        assert!(gradient_paths(&node, Default::default()).is_empty(), "zero-width brush strokes do not paint");
        for item in &mut node.appearance.items {
            if let super::super::AppearanceItem::Stroke(st) = item {
                st.width = 10.0;
            }
        }
        node.opacity = 0.0;
        assert!(gradient_paths(&node, Default::default()).is_empty());
        node.opacity = 1.0;
        node.visible = false;
        assert!(gradient_paths(&node, Default::default()).is_empty());
    }

    #[test]
    fn placed_ramp_prepares_valid_boundaries_and_rejects_nonfinite_ones() {
        let paint = |offsets: &[f32]| {
            let stops = offsets.iter().map(|t| GradientStop::new(*t, Color::rgb(1.0, 0.0, 0.0))).collect();
            GradientPaint::new(Gradient::new(GradientKind::Linear, stops))
        };
        let prepared = PlacedRamp::new(paint(&[1.0, -1.0, 0.5, 0.5, 2.0]));
        let places = prepared.places.as_ref().unwrap();
        assert!(places.len() >= 2, "cached boundaries contain a span");
        assert!(places.windows(2).all(|w| w[0] < w[1]));
        assert!(places.contains(&0.5) && places.iter().all(|t| (0.0..=1.0).contains(t)));
        assert!(PlacedRamp::new(paint(&[0.0, f32::NAN, 1.0])).places.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::super::analysis::effects_grid;
    use super::super::replaced::{FlattenedArt, shown_on};
    use super::*;
    use vectorcraft_color::cms::{self, Cms, ColorSettings, DEVICE_CMYK};
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientMethod, GradientStop};
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, ImageObject, NodeId, OpacityMask};

    include!("../../engine/src/tests/support/cmd/flatten/compose/tests.rs");

    /// The looks at the outline of a clipping path take from one budget for all the art inside it. Once
    /// that is used up, the path counts as one that hides part of the art.
    #[test]
    fn a_detailed_clip_shares_its_work_across_children() {
        let points: Vec<_> = (0..256)
            .map(|i| {
                let theta = f64::from(i) * std::f64::consts::TAU / 256.0;
                Point::new(100.0 * theta.cos(), 100.0 * theta.sin())
            })
            .collect();
        let mask = po::Shape::new(PathData::single(SubPath::polyline(&points, true)), FillRule::NonZero, 0);
        let bounds = Rect::new(-45.0, -45.0, 45.0, 45.0);
        let mut known = WholeOutlines::default();
        let before = known.work;
        assert!(known.shows_all(0, &mask, bounds));
        let per_child = before - known.work;
        assert!(per_child > 0);

        let mut limited = WholeOutlines { work: per_child * 4 + 1, ..WholeOutlines::default() };
        for child in 0..32 {
            assert!(known.shows_all(0, &mask, bounds));
            assert_eq!(limited.shows_all(0, &mask, bounds), child < 4);
        }
        assert_eq!(limited.work, 0);
    }

    /// Art at an infinite place has a box that is not finite, and art without an area has no box.
    #[test]
    fn shown_boxes_keep_invalid_bounds_for_the_division_guard() {
        let mut b = Builder::default();
        for x in [f64::INFINITY, 5.0] {
            let point = PathData::single(SubPath::polyline(&[Point::new(x, 5.0)], false));
            b.shape(point, FillRule::NonZero, Kind::Vector).unwrap();
        }

        let boxes = b.shown_boxes();

        let invalid = boxes[0].unwrap();
        assert!(invalid.area().is_nan() && !finite(&invalid));
        assert!(boxes[1].is_none());
    }

    /// A blue square inside `levels` groups, each over a red square and set up by `tweak`,
    /// composited where they all overlap: the color and how many times a group's contents were
    /// composited.
    fn nested(levels: u64, tweak: fn(&mut Node)) -> (Px, usize) {
        let square = |id: u64, r: f32, b: f32| {
            let paint = Appearance::basic(Paint::solid(Color::rgb(r, 0.0, b)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), paint))
        };
        let mut art = square(1, 0.0, 1.0);
        for i in 1..=levels {
            let mut g = Node::group(NodeId(2 * i), vec![square(2 * i + 1, 1.0, 0.0), art]);
            tweak(&mut g);
            art = Arc::new(g);
        }
        let mut builder = Builder::default();
        let elems = [builder.elem(&art).unwrap()];
        let sources: Vec<usize> = (0..builder.shapes.len()).collect();
        let mut c = Composer::new(&sources);
        let px = c.eval(&elems, CLEAR);
        (px, c.groups_drawn)
    }

    #[test]
    fn nested_groups_composite_over_nothing_once() {
        let on: fn(&mut Node) = |g| g.knockout = Knockout::On;
        let half: fn(&mut Node) = |g| (g.knockout, g.opacity) = (Knockout::On, 0.5);
        let multiply: fn(&mut Node) = |g| g.blend = BlendMode::Multiply;
        let near = |a: Px, b: Px| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);

        // The blue knocks out every red.
        let (px, drawn) = nested(12, on);
        assert!(near(px, [0.0, 0.0, 1.0, 1.0]), "{px:?}");
        assert_eq!(drawn, 12, "each knockout group composites once");
        // The inner group's knockout shape is opaque, and each group halves what it shows.
        let (px, _) = nested(2, half);
        assert!(near(px, [0.0, 0.0, 1.0, 0.25]), "{px:?}");
        assert_eq!(nested(12, half).1, 12, "each translucent knockout group composites once");
        // A group that blends composites over each backdrop it meets, one more for each group
        // around it, and once over nothing.
        let drawn = nested(12, multiply).1;
        assert!(drawn <= 12 * 12, "{drawn} groups composited");
    }

    /// The first ones of a list are left out in few looks: three when it is one, as in a stack of objects
    /// that all cover a region, and far fewer than the list holds when it is many.
    #[test]
    fn the_first_ones_are_left_out_in_few_looks() {
        for len in [0, 1, 2, 3, 7, 1000] {
            let list: Vec<usize> = (0..len).collect();
            for out in [0, 1, 2, 3, 5, 700, 999, 1000] {
                let looks = std::cell::Cell::new(0);
                let rest = without_first(&list, |v| {
                    looks.set(looks.get() + 1);
                    *v < out
                });
                assert_eq!(rest, list.get(out..).unwrap_or_default(), "{out} of {len}");
                let most = if out <= 1 { 3 } else { 24 };
                assert!(looks.get() <= most, "{out} of {len}: {} looks", looks.get());
            }
        }
    }

    /// The members with a shape in a region are found in paint order, also past shapes that belong to none
    /// of them: before the first one, between two and after the last one.
    #[test]
    fn members_in_a_region_are_found_past_shapes_of_none() {
        let mut builder = Builder::default();
        let square = |id: u64| {
            let paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), paint))
        };
        let group = Arc::new(Node::group(NodeId(9), (6..9).map(square).collect()));
        let made: Vec<Elem> = (0..6).map(square).chain([group]).filter_map(|n| builder.elem(&n)).collect();
        // The squares 1, 2 and 4, and the group, whose shapes are 6 to 8.
        let elems: Vec<Elem> = made.into_iter().enumerate().filter(|(i, _)| [1, 2, 4, 6].contains(i)).map(|(_, e)| e).collect();
        let cases: [(&[usize], &[usize]); _] =
            [(&[0, 3, 4], &[4]), (&[0, 1, 3, 5, 7, 8], &[1, 6]), (&[1, 2, 4, 6], &[1, 2, 4, 6]), (&[0, 3, 5, 9], &[]), (&[], &[])];
        for (sources, found) in cases {
            let starts: Vec<usize> = in_region(&elems, sources).map(|e| e.shapes.start).collect();
            assert_eq!(starts, found, "{sources:?}");
        }
    }

    /// A region composites the objects that cover it, and no other ones: in a row of see-through squares,
    /// in a group of any kind and with a square over all of them.
    #[test]
    fn a_region_draws_only_the_objects_that_cover_it() {
        let square = |id: u64, r: Rect| {
            let paint = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), shapes::rectangle(r), paint);
            n.opacity = 0.5;
            Arc::new(n)
        };
        type Tweak = fn(&mut Node);
        let tweaks: [(&str, Tweak); _] = [
            ("a plain group", |_| {}),
            ("a see-through group", |g| g.opacity = 0.5),
            ("a knockout group", |g| g.knockout = Knockout::On),
            ("a group that blends", |g| g.blend = BlendMode::Multiply),
        ];
        // The red squares take up the shapes 0 to 99, and the one over all of them 100.
        let row = || (0..100_u32).map(|i| square(u64::from(i) + 1, Rect::new(f64::from(i), 0.0, f64::from(i) + 0.5, 1.0)));
        for (what, tweak) in tweaks {
            let composited = |children: Vec<Arc<Node>>, sources: &[usize]| {
                let mut group = Node::group(NodeId(200), children);
                tweak(&mut group);
                let mut builder = Builder::default();
                let elems = [builder.elem(&group).unwrap()];
                let mut c = Composer::new(sources);
                let px = c.eval(&elems, CLEAR);
                let shown = builder.shown_fills(&elems, sources).is_some();
                (px, shown, c.elems_drawn)
            };
            let over = || square(101, Rect::new(0.0, 0.0, 100.0, 1.0));
            let alone = composited(vec![square(1, Rect::new(0.0, 0.0, 0.5, 1.0)), over()], &[0, 1]);
            assert!(alone.0[3] > 0.0 && alone.1, "{what}: {alone:?}");
            for at in [0, 57, 99] {
                assert_eq!(composited(row().chain([over()]).collect(), &[at, 100]), alone, "{what}, square {at}");
            }
            let (px, shown, drawn) = composited(row().collect(), &[]);
            assert_eq!((px, shown, drawn), (CLEAR, false, 0), "{what}, beside the squares");
        }
    }

    /// In each region of a knockout group, the top one of the elements that cover it shows, also from a
    /// neutral group in it, and art at 0% opacity erases only where it lies.
    #[test]
    fn a_knockout_group_composites_the_elements_of_its_neutral_groups_in_each_region() {
        let square = |id: u64, color: Color| {
            let paint = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), paint)
        };
        let (blue, red, green) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0));
        let mut clear = square(4, red);
        clear.opacity = 0.0;
        let neutral = Node::group(NodeId(5), vec![Arc::new(square(2, red)), Arc::new(square(3, green))]);
        let mut group = Node::group(NodeId(6), [square(1, blue), neutral, clear].into_iter().map(Arc::new).collect());
        group.knockout = Knockout::On;
        let mut builder = Builder::default();
        let elems = [builder.elem(&group).unwrap()];
        // The shapes: blue 0, red 1, green 2 and the clear one 3.
        let Body::Group { children, .. } = &elems[0].body else { panic!("a group") };
        let starts = |sources: Option<&[usize]>| knockout_elements(children, sources).iter().map(|e| e.shapes.start).collect::<Vec<_>>();
        assert_eq!(starts(None), [0, 1, 2, 3]);
        assert_eq!(starts(Some(&[0, 2])), [0, 2]);
        let cases: [(&[usize], Px, bool); _] = [
            (&[0], [0.0, 0.0, 1.0, 1.0], false),
            (&[0, 1], [1.0, 0.0, 0.0, 1.0], false),
            (&[0, 2], [0.0, 1.0, 0.0, 1.0], false),
            (&[0, 1, 2], [0.0, 1.0, 0.0, 1.0], false),
            (&[0, 2, 3], CLEAR, true),
            (&[0, 3], CLEAR, true),
        ];
        for (sources, px, erased) in cases {
            assert_eq!(Composer::new(sources).eval(&elems, CLEAR), px, "{sources:?}");
            assert_eq!(builder.shown_fills(&elems, sources).map(|shown| shown.erased), Some(erased), "{sources:?}");
        }
    }

    fn spot_swatch(name: &str, color: Color) -> vectorcraft_color::Swatch {
        vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true }
    }

    /// The ink of a gradient from a spot ink to paper falls as the gradient's own mix does: evenly in
    /// a Classic one, along the lightness of a Perceptual one. The colors around the hue wheel
    /// between two colors are no mixes of inks.
    #[test]
    fn the_spot_ink_of_a_gradient_follows_its_mix() {
        let red = Color::rgb(0.8, 0.0, 0.4);
        let (placed, converted) = Default::default();
        let ink = |offset, color, tint| GradientStop { swatch: Some("Ink".into()), tint, ..GradientStop::new(offset, color) };
        let plates = |method, first, last: GradientStop| {
            let mut doc = super::super::Document::new(10.0, 10.0);
            doc.swatches.push(spot_swatch("Ink", first));
            let mut inks = SpotInks {
                doc: &doc,
                placed: &placed,
                converted: &converted,
                converts_all: false,
                images: false,
                names: vec![],
                separated: 0,
                conflicting_plates: false,
            };
            let g = Gradient { method, ..Gradient::new(GradientKind::Linear, vec![ink(0.0, first, 1.0), last]) };
            inks.gradient(&g, false).unwrap()
        };
        let paper = GradientStop::new(1.0, Color::WHITE);
        // Halfway in lightness, the mix holds 40.6% of the ink.
        for (method, half) in [(GradientMethod::Classic, 0.5), (GradientMethod::Perceptual, 0.406)] {
            let got = plates(method, red, paper.clone());
            assert!(got.by_plate, "{method:?}");
            for (at, want) in [(0.0, 1.0), (0.5, half), (1.0, 0.0)] {
                assert!((got.tint(0, Some(at)) - want).abs() < 0.02, "{method:?} at {at}: {}", got.tint(0, Some(at)));
            }
        }
        let hue = GradientMethod::HueClockwise;
        assert!(!plates(hue, red, paper.clone()).by_plate);
        assert!(plates(hue, red, GradientStop { offset: 0.0, ..paper.clone() }).by_plate, "a hard stop");
        let clear = GradientStop { opacity: 0.0, ..ink(1.0, red, 1.0) };
        assert!(plates(hue, red, clear).by_plate, "one color that fades out");

        let cms = Arc::new(Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap());
        cms::with_active(cms, || {
            for black in [Color::BLACK, Color::gray(1.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)] {
                let got = plates(hue, black, paper.clone());
                assert!(got.by_plate, "{black:?}");
                assert!((got.tint(0, Some(0.5)) - 0.5).abs() < 0.02);
            }
            let near_gray = Color::rgb(0.501, 0.5, 0.5);
            assert!(!plates(hue, near_gray, paper).by_plate, "a near-gray still interpolates saturation");
        });
    }

    /// Registration prints on every plate, so a gradient from it to a spot ink keeps the plate of that
    /// ink at the tint its stops have.
    #[test]
    fn a_gradient_from_registration_to_a_spot_ink_adds_both_up_on_its_plate() {
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        let mut doc = super::super::Document::new(10.0, 10.0);
        doc.swatches.push(spot_swatch("Gold", gold));
        let (placed, converted) = Default::default();
        for tint in [1.0, 0.4] {
            let stop = |offset, color, name: &str| GradientStop { swatch: Some(name.into()), tint, ..GradientStop::new(offset, color) };
            let stops = vec![stop(0.0, Color::cmyk(1.0, 1.0, 1.0, 1.0), REGISTRATION), stop(1.0, gold, "Gold")];
            let g = Gradient { method: GradientMethod::Classic, ..Gradient::new(GradientKind::Linear, stops) };
            let mut inks = SpotInks {
                doc: &doc,
                placed: &placed,
                converted: &converted,
                converts_all: false,
                images: false,
                names: vec![],
                separated: 0,
                conflicting_plates: false,
            };
            let plates = inks.gradient(&g, true).unwrap();
            for at in [0.0, 0.25, 0.5, 1.0] {
                let got = plates.tint(0, Some(at));
                assert!((got - tint).abs() < 0.02, "{tint} at {at}: {got}");
            }
        }
    }

    /// The swatches of two placed files share a plate when they define the same ink.
    #[test]
    fn placed_files_that_define_the_same_ink_share_its_plate() {
        let doc = super::super::Document::new(10.0, 10.0);
        let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
        let placed =
            [("a", gold), ("b", gold), ("c", Color::cmyk(0.0, 0.5, 0.8, 0.1))].map(|(key, color)| (key.to_owned(), spot_swatch("Gold", color)));
        let (placed, converted) = (placed.into(), Default::default());
        let mut inks = SpotInks {
            doc: &doc,
            placed: &placed,
            converted: &converted,
            converts_all: false,
            images: false,
            names: vec![],
            separated: 0,
            conflicting_plates: false,
        };
        assert_eq!(["a", "b", "c", "b"].map(|key| inks.index(key)), [Some(0), Some(0), Some(1), Some(0)]);
    }

    /// Registration prints by itself on the plates of the output that no art in the region prints on.
    /// The ink of a placed file prints on the plate of the document's own swatch only when both are
    /// the same. Two of those plates are listed however many there are.
    #[test]
    fn registration_beside_a_placed_ink_has_the_plates_that_ink_does_not_print_on() {
        let gold = Color::cmyk(0.1, 0.3, 0.8, 0.0);
        let mut doc = super::super::Document::new(10.0, 10.0);
        let others =
            [("Leaf", Color::cmyk(0.8, 0.0, 1.0, 0.2)), ("Sky", Color::cmyk(0.6, 0.1, 0.0, 0.0)), ("Shell", Color::cmyk(0.0, 0.7, 0.3, 0.0))];
        doc.swatches.push(spot_swatch("Gold", gold));
        doc.swatches.extend(others.map(|(name, color)| spot_swatch(name, color)));
        let placed = [("a", gold), ("b", Color::cmyk(0.0, 0.5, 0.8, 0.1))].map(|(key, color)| (key.to_owned(), spot_swatch("Gold", color)));
        let (placed, converted) = (placed.into(), Default::default());
        let names = ["Gold", "Leaf", "Sky", "Shell"].map(str::to_owned).to_vec();
        let mut inks = SpotInks {
            doc: &doc,
            placed: &placed,
            converted: &converted,
            converts_all: false,
            images: true,
            names,
            separated: 4,
            conflicting_plates: false,
        };
        for (key, others) in [("a", vec![1, 2]), ("b", vec![0, 1])] {
            let ink = inks.index(key).unwrap();
            assert_eq!(inks.unprinted(&BTreeSet::from([ink])), others, "{key}");
        }
    }

    /// An opaque fill hides a gradient whose blend mode doesn't change smoothly, but not when it overprints
    /// and leaves the inks below it.
    #[test]
    fn an_overprinting_fill_does_not_hide_a_blended_gradient() {
        let square = |id: u64, paint: Paint| {
            let look = Appearance::basic(paint, Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.0))];
        let mut below = square(1, Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
        below.blend = BlendMode::Overlay;
        for overprint in [false, true] {
            let mut black = square(2, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
            black.appearance.fill_mut().unwrap().overprint = overprint;
            let mut builder = Builder { cmyk: true, overprints: Some(DiscardWhite::new(false)), ..Default::default() };
            let elems: Vec<Elem> = [&below, &black].into_iter().filter_map(|n| builder.elem(n)).collect();
            let sources: Vec<usize> = (0..builder.shapes.len()).collect();
            assert_eq!((elems.len(), sources.len()), (2, 2));
            assert_eq!(smooth_region(&elems, &sources), !overprint, "overprint {overprint}");
        }
    }

    /// Registration that an opaque fill or object covers is not in the region, and neither is its blending
    /// mode. A see-through or overprinting one leaves both.
    #[test]
    fn a_region_has_no_registration_that_an_opaque_fill_covers() {
        let doc = super::super::Document::new(10.0, 10.0);
        let (placed, converted) = Default::default();
        let marks = || {
            let mut marks = FillLayer::new(Paint::registration());
            marks.blend = BlendMode::Hue;
            AppearanceItem::Fill(marks)
        };
        let cyan = |opacity: f32, overprint: bool| {
            let cyan = FillLayer::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
            AppearanceItem::Fill(FillLayer { opacity, overprint, ..cyan })
        };
        let node = |id: u64, items: Vec<AppearanceItem>| {
            let look = Appearance { items, ..Default::default() };
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        for (opacity, overprint, shows) in [(1.0, false, false), (0.5, false, true), (1.0, true, true)] {
            let apart = vec![node(1, vec![marks()]), node(2, vec![cyan(opacity, overprint)])];
            for art in [vec![node(1, vec![marks(), cyan(opacity, overprint)])], apart] {
                let inks = SpotInks {
                    doc: &doc,
                    placed: &placed,
                    converted: &converted,
                    converts_all: true,
                    images: false,
                    names: vec![],
                    separated: 0,
                    conflicting_plates: true,
                };
                let mut builder = Builder { cmyk: true, overprints: Some(DiscardWhite::new(false)), spots: Some(inks), ..Default::default() };
                let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
                let sources: Vec<usize> = (0..builder.shapes.len()).collect();
                let found = RegionSpots::of(&elems, &sources, builder.spots.as_ref().unwrap());
                let found = found.map(|f| (f.registration, f.by_plate));
                assert_eq!(found, shows.then_some((true, false)), "{} objects, {opacity} {overprint}", art.len());
            }
        }
    }

    /// Whether see-through or blended art shows in a region that all of the art covers.
    #[test]
    fn see_through_art_shows_unless_opaque_art_covers_it() {
        let square = |id: u64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        let with = |mut n: Node, tweak: fn(&mut Node)| {
            tweak(&mut n);
            n
        };
        let half: fn(&mut Node) = |n| n.opacity = 0.5;
        let clear: fn(&mut Node) = |n| n.opacity = 0.0;
        let overprint: fn(&mut Node) = |n| n.appearance.fill_mut().unwrap().overprint = true;
        let knockout: fn(&mut Node) = |n| n.knockout = Knockout::On;
        let group = |art: Vec<Node>| Node::group(NodeId(9), art.into_iter().map(Arc::new).collect());
        let subgroup = Node::group(NodeId(10), vec![Arc::new(with(square(2), clear))]);
        let cases = [
            ("two opaque squares", vec![square(1), square(2)], false),
            ("a see-through square on top", vec![square(1), with(square(2), half)], true),
            ("a see-through square under an opaque one", vec![with(square(1), half), square(2)], false),
            ("a see-through square under an overprinting one", vec![with(square(1), half), with(square(2), overprint)], true),
            ("a multiplying square on top", vec![square(1), with(square(2), |n| n.blend = BlendMode::Multiply)], true),
            ("a clear square on top", vec![square(1), with(square(2), clear)], false),
            ("an opaque square in a see-through group", vec![with(group(vec![square(1)]), half)], true),
            ("a clear square in a group", vec![group(vec![square(1), with(square(2), clear)])], false),
            ("a clear square in a knockout group", vec![with(group(vec![square(1), with(square(2), clear)]), knockout)], true),
            ("a clear square in a neutral subgroup over a knockout sibling", vec![with(group(vec![square(1), subgroup]), knockout)], true),
            ("a clear square under one in a knockout group", vec![with(group(vec![with(square(1), clear), square(2)]), knockout)], false),
        ];
        for (what, art, changes) in cases {
            let mut builder = Builder::default();
            let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
            let sources: Vec<usize> = (0..builder.shapes.len()).collect();
            assert_eq!(builder.shown_fills(&elems, &sources).map(|shown| shown.blended || shown.erased), Some(changes), "{what}");
        }
        assert!(Builder::default().shown_fills(&[], &[]).is_none());
    }

    #[test]
    fn clear_elements_erase_only_where_their_knockout_coverage_shows() {
        let square = |id| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        let clear = |mut n: Node, knockout_shape| {
            n.opacity = 0.0;
            n.knockout_shape = knockout_shape;
            n
        };
        let subgroup = |knockout_shape| {
            let children = [square(3), clear(square(4), knockout_shape)].into_iter().map(Arc::new).collect();
            Node::group(NodeId(2), children)
        };
        let cases = [
            (clear(square(2), false), true),
            (clear(square(2), true), false),
            (clear(subgroup(false), false), false),
            (clear(subgroup(true), false), true),
            (clear(subgroup(true), true), false),
        ];
        for (element, erased) in cases {
            let mut group = Node::group(NodeId(5), vec![Arc::new(square(1)), Arc::new(element)]);
            group.knockout = Knockout::On;
            let mut builder = Builder::default();
            let elems = [builder.elem(&group).unwrap()];
            let sources: Vec<_> = (0..builder.shapes.len()).collect();
            assert_eq!(Composer::new(&sources).eval(&elems, CLEAR)[3] < 1.0, erased);
            assert_eq!(builder.shown_fills(&elems, &sources).unwrap().erased, erased);
        }
    }

    /// The areas where objects that paint nothing erase art of a knockout group, in a region that is
    /// rasterized and in art without regions: under a clear image as under a clear path, where an
    /// opacity mask hides an object, under a piece of a mesh-warped image, and in a group that is drawn
    /// as pixels. Each case: the art, whether its group is a knockout group, and whether it erases.
    #[test]
    fn clear_images_and_paths_erase_the_art_under_them() {
        let square = |id| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
        };
        let image = || {
            let (key, xf) = ("image".into(), craft_geom::Affine::IDENTITY);
            let image = ImageObject { key, width: 5, height: 10, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(NodeId(2), NodeKind::Image(Box::new(image)))
        };
        let clear = |mut n: Node| {
            n.opacity = 0.0;
            n
        };
        let shape = |mut n: Node| {
            n.knockout_shape = true;
            n
        };
        let group = |id, art: Vec<Node>| Node::group(NodeId(id), art.into_iter().map(Arc::new).collect());
        let feathered = |art| {
            let mut n = group(6, art);
            let params = serde_json::json!({"radius": 1.0});
            n.appearance.effects.push(super::super::Effect { id: "stylize.feather".into(), params, visible: true });
            n
        };
        // Black mask art hides all of the object.
        let masked = |n: Node, disabled| {
            let mut mask = OpacityMask::new(square(8), true);
            mask.disabled = disabled;
            n.with_mask(Some(Box::new(mask)))
        };
        let hidden = |mut n: Node| {
            n.visible = false;
            n
        };
        let knocking_out = |mut n: Node| {
            n.knockout = Knockout::On;
            n
        };
        let clipped = |mut art: Vec<Node>| {
            let mut outline = square(9);
            outline.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            art.insert(0, outline);
            let mut n = group(10, art);
            n.set_clips(true);
            n
        };
        let clipped_piece = |art: Node| {
            let mut n = clipped(vec![art]);
            n.extras_mut().warp_piece = true;
            n
        };
        let piece = || clipped_piece(image());
        let other_piece = || {
            let mut other = image();
            let NodeKind::Image(im) = &mut other.kind else { panic!("an image") };
            im.key = "other image".into();
            clipped_piece(other)
        };
        let cases = [
            ("a masked path", vec![square(1), masked(square(2), false)], true, true),
            ("a path with a disabled mask", vec![square(1), masked(square(2), true)], true, false),
            ("a masked path whose mask shapes the knockout", vec![square(1), shape(masked(square(2), false))], true, false),
            ("a masked path, no knockout", vec![square(1), masked(square(2), false)], false, false),
            ("a masked path in a neutral group", vec![square(1), group(7, vec![masked(square(2), false)])], true, true),
            ("a masked path in a feathered group", vec![feathered(vec![square(1), masked(square(2), false)])], true, true),
            ("a feathered group with a masked path, no knockout", vec![feathered(vec![square(1), masked(square(2), false)])], false, false),
            ("a masked path alone in a feathered group", vec![feathered(vec![masked(square(2), false)])], true, false),
            ("a masked path in a hidden group", vec![feathered(vec![square(1), hidden(group(7, vec![masked(square(2), false)]))])], true, false),
            ("a masked path in a feathered knockout group", vec![knocking_out(feathered(vec![square(1), masked(square(2), false)]))], false, true),
            ("a clipped masked path in a feathered group", vec![feathered(vec![clipped(vec![masked(square(2), false)])])], true, false),
            ("clipped pieces of a warped image in a feathered group", vec![feathered(vec![clipped(vec![piece(), piece()])])], true, false),
            ("a piece of a warped image", vec![square(1), piece()], true, true),
            ("pieces of one warped image", vec![piece(), piece()], true, false),
            ("pieces of two warped images", vec![piece(), other_piece()], true, true),
            ("pieces of two warped images in a feathered group", vec![feathered(vec![piece(), other_piece()])], true, true),
            ("a piece of a warped image that is clear", vec![square(1), clipped_piece(clear(image()))], true, true),
            ("a piece of a warped image, no knockout", vec![square(1), piece()], false, false),
            ("a piece of a warped image in a feathered group", vec![feathered(vec![square(1), piece()])], true, true),
            ("pieces of one warped image in a feathered group", vec![feathered(vec![piece(), piece()])], true, false),
            ("a clear path", vec![square(1), clear(square(2))], true, true),
            ("a clear image", vec![square(1), clear(image())], true, true),
            ("a clear image, no knockout", vec![square(1), clear(image())], false, false),
            ("a clear image whose opacity shapes the knockout", vec![square(1), shape(clear(image()))], true, false),
            ("an image in a clear group", vec![square(1), clear(group(7, vec![image()]))], true, true),
            ("a clear image in a clear group", vec![square(1), clear(group(7, vec![clear(image())]))], true, false),
            ("a clear image in a neutral group", vec![square(1), group(7, vec![clear(image())])], true, true),
            ("an image", vec![square(1), image()], true, false),
            ("a clear path in a feathered group", vec![feathered(vec![square(1), clear(square(2))])], true, true),
            ("a feathered group, no knockout", vec![feathered(vec![square(1), clear(square(2))])], false, false),
        ];
        for (what, art, knockout, erases) in cases {
            let mut group = group(5, art);
            group.knockout = if knockout { Knockout::On } else { Knockout::Neutral };
            let mut builder = Builder::default();
            let elems = [builder.elem(&group).unwrap()];
            let (erasing, paints) = (builder.erasing(&elems), builder.painting(&elems));
            let sources: Vec<usize> = (0..builder.shapes.len()).collect();
            let region = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 10.0));
            assert_eq!(builder.erased_region(&erasing, &paints, &sources, &region).is_some(), erases, "{what}, in a region");
            let mut areas = FlattenedArt::default();
            areas.extend(builder.erased_areas(&elems, &erasing, None));
            let shown = [Rect::new(1.0, 1.0, 4.0, 9.0), Rect::new(20.0, 1.0, 24.0, 9.0)].map(|sheet| areas.shows_on(Some(&[sheet])));
            assert_eq!(shown, [erases, false], "{what}, without regions");
        }
        // Such an object under the art, or over bare paper, erases nothing.
        for (what, below) in [("a clear image", clear(image())), ("a masked path", masked(square(2), false))] {
            let mut group = group(5, vec![below, square(1)]);
            group.knockout = Knockout::On;
            let mut builder = Builder::default();
            let elems = [builder.elem(&group).unwrap()];
            let (erasing, paints) = (builder.erasing(&elems), builder.painting(&elems));
            assert_eq!(erasing, [true, false], "{what}");
            let region = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 10.0));
            for sources in [&[0, 1][..], &[0]] {
                assert!(builder.erased_region(&erasing, &paints, sources, &region).is_none(), "{what}, {sources:?}");
            }
            assert!(builder.erased_areas(&elems, &erasing, None).is_empty(), "{what}, without regions");
        }
    }

    /// A spot ink shows on top and through an overprinting fill, not under one that knocks it out.
    #[test]
    fn a_spot_ink_shows_through_an_overprinting_fill() {
        let square = |id: u64, ink: Option<&str>, overprint: bool| {
            let mut paint = Paint::solid(Color::BLACK);
            if let Paint::Solid { swatch, .. } = &mut paint {
                *swatch = ink.map(str::to_owned);
            }
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
            n.appearance.fill_mut().unwrap().overprint = overprint;
            n
        };
        let spots = HashSet::from(["Ink".to_owned()]);
        let ink = Some("Ink");
        let cases = [
            ("the ink on top", [square(1, None, false), square(2, ink, false)], 1),
            ("the ink under a fill", [square(1, ink, false), square(2, None, false)], 0),
            ("the ink under an overprinting fill", [square(1, ink, false), square(2, None, true)], 1),
            ("two fills of the ink", [square(1, ink, false), square(2, ink, true)], 2),
        ];
        for (what, art, expected) in cases {
            let mut builder = Builder { spot_swatches: Some(&spots), ..Default::default() };
            let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
            let sources: Vec<usize> = (0..builder.shapes.len()).collect();
            let shown = builder.shown_fills(&elems, &sources).unwrap();
            assert_eq!((shown.blended, shown.spots), (false, expected), "{what}");
        }
    }

    /// A solid fill or a gradient stop that links to one of the spot swatches prints a spot ink.
    #[test]
    fn paints_that_link_to_a_spot_swatch_print_its_ink() {
        let spots = HashSet::from(["Ink".to_owned()]);
        let builder = Builder { spot_swatches: Some(&spots), ..Default::default() };
        for (link, expected) in [(None, false), (Some("Process"), false), (Some("Ink"), true)] {
            let swatch = link.map(str::to_owned);
            let mut solid = Paint::solid(Color::BLACK);
            if let Paint::Solid { swatch: to, .. } = &mut solid {
                to.clone_from(&swatch);
            }
            let mut stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
            stops[1].swatch = swatch;
            let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            assert_eq!([solid, gradient].map(|paint| builder.is_spot(&paint)), [expected; 2], "{link:?}");
        }
    }

    /// Which shapes of art lose their outlines: the ones that lie wholly under one fill that hides
    /// them, through the groups and clipping paths around it.
    #[test]
    fn art_wholly_under_an_opaque_fill_has_no_outline() {
        let square = |x: f64, y: f64, size: f64| shapes::rectangle(Rect::new(x, y, x + size, y + size));
        let node = |id: u64, path: PathData| Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let clip_group = |id: u64, clip: PathData, art: Vec<Node>| {
            let mut mask = node(id + 1, clip);
            mask.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            let children = std::iter::once(mask).chain(art).map(Arc::new).collect();
            Node::new(NodeId(id), NodeKind::Group { children, clip: true })
        };
        let under = || node(1, square(40.0, 40.0, 20.0));
        let over = || node(2, square(0.0, 0.0, 100.0));
        let with = |mut n: Node, change: fn(&mut Node)| {
            change(&mut n);
            n
        };
        let circle = || node(2, shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)));
        let grouped = |change: fn(&mut Node)| with(Node::group(NodeId(5), vec![Arc::new(over())]), change);
        let cases: Vec<(&str, Vec<Node>, &[bool])> = vec![
            ("under a square", vec![under(), over()], &[true, false]),
            ("the same outline", vec![node(1, square(0.0, 0.0, 100.0)), over()], &[true, false]),
            ("over the square", vec![over(), under()], &[false, false]),
            ("sticking out", vec![node(1, square(90.0, 40.0, 20.0)), over()], &[false, false]),
            ("under two halves", vec![under(), node(2, square(0.0, 0.0, 50.0)), node(3, square(50.0, 0.0, 100.0))], &[false; 3]),
            ("inside a circle", vec![under(), circle()], &[true, false]),
            ("in a corner of a circle", vec![node(1, square(2.0, 2.0, 5.0)), circle()], &[false, false]),
            ("under a half-transparent square", vec![under(), with(over(), |n| n.opacity = 0.5)], &[false, false]),
            ("under a multiplying square", vec![under(), with(over(), |n| n.blend = BlendMode::Multiply)], &[false, false]),
            ("under a half-transparent fill", vec![under(), with(over(), |n| n.appearance.fill_mut().unwrap().opacity = 0.5)], &[false, false]),
            ("under an overprinting fill", vec![under(), with(over(), |n| n.appearance.fill_mut().unwrap().overprint = true)], &[false, false]),
            ("under a group", vec![under(), grouped(|_| {})], &[true, false]),
            ("under a half-transparent group", vec![under(), grouped(|n| n.opacity = 0.5)], &[false, false]),
            ("under a knockout group", vec![under(), grouped(|n| n.knockout = Knockout::On)], &[false, false]),
            (
                "under a neutral clip group in a knockout group",
                vec![with(Node::group(NodeId(8), vec![Arc::new(under()), Arc::new(clip_group(5, square(0.0, 0.0, 100.0), vec![over()]))]), |n| {
                    n.knockout = Knockout::On;
                    Arc::make_mut(&mut n.children_mut().unwrap()[1]).knockout = Knockout::Neutral;
                })],
                &[false; 3],
            ),
            (
                "inside a half-transparent group",
                vec![with(Node::group(NodeId(5), vec![Arc::new(under()), Arc::new(over())]), |n| n.opacity = 0.5)],
                &[true, false],
            ),
            ("under clipped art", vec![under(), clip_group(5, square(30.0, 30.0, 40.0), vec![over()])], &[true, false, false]),
            ("beside clipped art", vec![under(), clip_group(5, square(50.0, 30.0, 40.0), vec![over()])], &[false; 3]),
            ("a clip group", vec![clip_group(5, square(30.0, 30.0, 40.0), vec![node(1, square(40.0, 40.0, 200.0))]), over()], &[true, true, false]),
            ("clipped art", vec![clip_group(5, square(50.0, 50.0, 90.0), vec![under()]), over()], &[true, true, false]),
            ("a clipping path without art", vec![clip_group(5, square(50.0, 50.0, 90.0), vec![]), over()], &[false, false]),
        ];
        for (what, art, hidden) in cases {
            let mut builder = Builder::default();
            let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
            builder.leave_out_hidden(&elems);
            let left_out: Vec<bool> = builder.shapes.iter().map(|s| s.path.is_empty()).collect();
            assert_eq!(left_out, hidden, "{what}");
        }
    }

    const DIAMOND: &str = "M50 0L100 50L50 100L0 50Z";
    const CIRCLE: &str = "M100 50C100 77.6 77.6 100 50 100C22.4 100 0 77.6 0 50C0 22.4 22.4 0 50 0C77.6 0 100 22.4 100 50Z";

    fn arranged(d: &str, rule: FillRule) -> po::Shape {
        po::Shape::new(PathData::from_bezpath(&BezPath::from_svg(d).unwrap()), rule, 0)
    }

    /// Whether a shape lies in another one is told without a path operation where the other outline encloses its
    /// bounds without coming near them, and where a place in the shape is seen outside the other one. The answer
    /// is that of the path operation.
    #[test]
    fn a_path_operation_tells_only_of_outlines_that_come_near_each_other() {
        const STROKE: &str = "M50 -3L103 50L50 103L-3 50ZM50 3L3 50L50 97L97 50Z";
        const ONE_WAY: &str = "M50 -3L103 50L50 103L-3 50ZM50 3L97 50L50 97L3 50Z";
        let (non_zero, even_odd) = (FillRule::NonZero, FillRule::EvenOdd);
        let cases = [
            ("a fill under its stroke", DIAMOND, STROKE, non_zero, false, 0),
            ("an opening by the even-odd rule", DIAMOND, ONE_WAY, even_odd, false, 0),
            ("no opening by the non-zero rule", DIAMOND, ONE_WAY, non_zero, true, 1),
            ("a thinner stroke", "M50 -2L102 50L50 102L-2 50ZM50 2L2 50L50 98L98 50Z", STROKE, non_zero, true, 1),
            ("well inside a circle", "M40 40H60V60H40Z", CIRCLE, non_zero, true, 0),
            ("near the edge of a circle", "M70 70H80V80H70Z", CIRCLE, non_zero, true, 1),
            ("beside a diamond", "M2 2H12V12H2Z", DIAMOND, non_zero, false, 0),
            ("contours that cancel, beside a diamond", "M2 2H12V12H2ZM2 2V12H12V2Z", DIAMOND, non_zero, true, 1),
            ("a second part that sticks out", "M45 12H55V28H45ZM80 12H90V28H80Z", DIAMOND, non_zero, false, 0),
            ("an upper end that sticks out", "M55 5H75V55H55Z", DIAMOND, non_zero, false, 0),
            ("a lower end that sticks out", "M55 45H75V95H55Z", DIAMOND, non_zero, false, 0),
            ("a corner that sticks out", "M40 40H78V78H40Z", DIAMOND, non_zero, false, 1),
            ("the same outline", DIAMOND, DIAMOND, non_zero, true, 1),
            ("beside the line that closes an open outline", "M40 30H60V45H40Z", "M50 0L100 50L50 100L0 50", non_zero, true, 0),
        ];
        for (what, shape, over, rule, inside, operations) in cases {
            let (shape, over) = (arranged(shape, non_zero), arranged(over, rule));
            let (before, mut work) = (COVER_OPERATIONS.get(), HIDING_WORK);
            let found = lies_in(&shape, shape.path.bounds().unwrap(), &over, &mut work);
            assert_eq!((found, COVER_OPERATIONS.get() - before), (inside, operations), "{what}");
            let rest = po::try_boolean_checked(&shape.path, shape.rule, &over.path, over.rule, po::BoolOp::Difference, THIN);
            assert_eq!(rest.is_ok_and(|rest| rest.is_empty()), inside, "the path operation: {what}");
        }
    }

    /// A contour that another one cancels paints nothing, so it is not seen outside the shape over it.
    #[test]
    fn a_contour_that_paints_nothing_does_not_stick_out() {
        let over = filled_outline(&arranged(DIAMOND, FillRule::NonZero).path);
        for (beside, out) in [("M2 2H12V12H2Z", true), ("M2 2H12V12H2ZM2 2V12H12V2Z", false)] {
            let shape = arranged(&format!("M40 40H60V60H40Z{beside}"), FillRule::NonZero);
            assert_eq!(sticks_out(&shape, shape.path.bounds().unwrap(), &over, FillRule::NonZero), out, "{beside}");
        }
    }

    /// A shape that only a path operation can tell of keeps its outline when too little work is left for it.
    #[test]
    fn a_shape_near_an_edge_needs_the_work_of_a_path_operation() {
        let (shape, over) = (arranged("M70 70H80V80H70Z", FillRule::NonZero), arranged(CIRCLE, FillRule::NonZero));
        let anchors = shape.path.anchor_count() + over.path.anchor_count();
        let needed = anchors * (TESTED_WORK + ANCHOR_WORK);
        for (left, inside) in [(anchors * TESTED_WORK - 1, false), (needed - 1, false), (needed, true)] {
            let mut work = left;
            let found = lies_in(&shape, shape.path.bounds().unwrap(), &over, &mut work);
            assert_eq!((found, work), (inside, 0), "{left} of {needed}");
        }
    }

    /// The one cover over a shape is found wherever it is among many others, with a see-through group between
    /// them whose own fills hide nothing below it.
    #[test]
    fn a_cover_is_found_among_many() {
        let square = |id: u64, x: f64, y: f64, size: f64| {
            let path = shapes::rectangle(Rect::new(x, y, x + size, y + size));
            Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let in_row = |id: u64, y: f64| square(id, 1000.0 + 10.0 * id as f64, y, 5.0);
        for at in [1, 2, 64, 65, 66, 128, 129, 150] {
            // From the top down.
            let mut art: Vec<Node> = (1..=150).map(|i| if i == at { square(i, 0.0, 0.0, 100.0) } else { in_row(i, 0.0) }).collect();
            let mut see_through = Node::group(NodeId(1000), (200..270).map(|i| Arc::new(in_row(i, 500.0))).collect());
            see_through.opacity = 0.5;
            art.insert(30, see_through);
            art.push(square(2000, 40.0, 40.0, 20.0));
            let mut builder = Builder::default();
            let elems: Vec<Elem> = art.iter().rev().filter_map(|n| builder.elem(n)).collect();
            builder.leave_out_hidden(&elems);
            let left_out: Vec<usize> = (0..builder.shapes.len()).filter(|&i| builder.shapes[i].path.is_empty()).collect();
            assert_eq!((left_out, builder.shapes.len()), (vec![0], 221), "the cover is number {at}");
        }
    }

    /// Covers that are away from a shape take one comparison for each [`COVER_BLOCK`] of them in a row.
    #[test]
    fn covers_away_from_a_shape_are_passed_over_together() {
        let square = |i: usize| po::Shape::new(shapes::rectangle(Rect::new(10.0 * i as f64, 0.0, 10.0 * i as f64 + 5.0, 5.0)), FillRule::NonZero, 0);
        let all: Vec<po::Shape> = (0..=10 * COVER_BLOCK).map(square).collect();
        let none = vec![false; all.len()];
        let mut covers = Covers::default();
        for (shape, over) in all.iter().enumerate().skip(1) {
            covers.push(Cover { shape, clips: vec![], bounds: over.path.bounds().unwrap() });
        }
        let mut hiding = hiding(&all, &none, covers);
        assert!(!hiding.is_hidden(0));
        assert_eq!(HIDING_WORK - hiding.work, 10);
    }

    fn hiding<'a>(shapes: &'a [po::Shape], none: &'a [bool], covers: Covers) -> Hiding<'a> {
        let (hidden, unwrapped) = (none.to_vec(), none.to_vec());
        Hiding { shapes, wraps: none, holds_wraps: none, covers, hidden, unwrapped, work: HIDING_WORK }
    }

    /// Covers in a see-through group hide nothing below it, and those in a clip group only what its clipping
    /// path shows. The art below is passed over with one comparison then, as it is beside all other covers.
    #[test]
    fn covers_that_hide_nothing_below_them_take_no_comparisons() {
        let square = |id: u64, at: f64, size: f64| {
            let path = shapes::rectangle(Rect::new(at, at, at + size, at + size));
            Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let mut see_through = Node::group(NodeId(2), vec![Arc::new(square(3, 0.0, 10_000.0))]);
        see_through.opacity = 0.5;
        let mut mask = square(5, 8000.0, 5.0);
        mask.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        let children = vec![Arc::new(mask), Arc::new(square(6, 0.0, 10_000.0))];
        let clipped = Node::new(NodeId(4), NodeKind::Group { children, clip: true });
        let art = [square(7, 40.0, 20.0), clipped, see_through, square(1, 9000.0, 5.0)];
        let mut builder = Builder::default();
        let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
        let none = vec![false; builder.shapes.len()];
        let mut hiding = hiding(&builder.shapes, &none, Covers::default());
        hiding.visit(&elems, false);
        // One for each shape but the topmost, which has no covers over it: both large squares, the clipping
        // path and the small square at the bottom.
        assert_eq!((HIDING_WORK - hiding.work, hiding.covers.list.len()), (4, 3));
        assert_eq!(hiding.hidden, none);
    }

    /// Type runs around the parts of a wrap object under opaque art while another part shows: their
    /// outlines, inside their clipping paths, are returned and do not cut the art over them. Those
    /// under a fill that is part of a wrap object too are not needed.
    #[test]
    fn the_outlines_of_covered_parts_of_a_wrap_object_that_shows_are_returned() {
        let square = |x: f64, y: f64, size: f64| shapes::rectangle(Rect::new(x, y, x + size, y + size));
        let node = |id: u64, path: PathData| Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let group = |id: u64, children: Vec<Node>| Node::group(NodeId(id), children.into_iter().map(Arc::new).collect());
        let wrapped = |mut n: Node| {
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
            n
        };
        let clipped = || {
            let mut clip = node(6, square(30.0, 30.0, 40.0));
            clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            let children = vec![Arc::new(clip), Arc::new(node(7, square(40.0, 40.0, 200.0)))];
            Node::new(NodeId(5), NodeKind::Group { children, clip: true })
        };
        let under = || node(1, square(40.0, 40.0, 20.0));
        let beside = || node(2, square(200.0, 0.0, 20.0));
        let over = || node(3, square(0.0, 0.0, 100.0));
        // The shapes left without an outline, and the bounds of the covered part.
        type Case<'a> = (&'a str, Vec<Node>, &'a [bool], Option<Rect>);
        let cases: [Case<'_>; 5] = [
            (
                "a part shows",
                vec![wrapped(group(9, vec![under(), beside()])), over()],
                &[true, false, false],
                Some(Rect::new(40.0, 40.0, 60.0, 60.0)),
            ),
            (
                "a clipped part",
                vec![wrapped(group(9, vec![clipped(), beside()])), over()],
                &[true, true, false, false],
                Some(Rect::new(40.0, 40.0, 70.0, 70.0)),
            ),
            ("no part shows", vec![wrapped(group(9, vec![under(), under()])), over()], &[true, true, false], None),
            ("under a wrap object", vec![wrapped(group(9, vec![under(), beside()])), wrapped(over())], &[true, false, false], None),
            ("without options", vec![group(9, vec![under(), beside()]), over()], &[true, false, false], None),
        ];
        for (what, art, left_out, covered) in cases {
            let mut builder = Builder { counts_wraps: true, ..Default::default() };
            let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
            let outlines = builder.leave_out_hidden(&elems);
            let empty: Vec<bool> = builder.shapes.iter().map(|s| s.path.is_empty()).collect();
            assert_eq!(empty, left_out, "{what}");
            assert_eq!(outlines.len(), usize::from(covered.is_some()), "{what}");
            for (at, expected) in outlines.iter().filter_map(PathData::bounds).zip(covered) {
                let off = [at.x0 - expected.x0, at.y0 - expected.y0, at.x1 - expected.x1, at.y1 - expected.y1];
                assert!(off.iter().all(|d| d.abs() < 0.01), "{what}: {at:?}");
            }
        }
    }

    /// Clipped art is part of a wrap object when all of the shapes that clip it together have
    /// options, or one of those whose overlap clips it.
    #[test]
    fn clipped_art_wraps_when_type_runs_around_its_whole_clipping_path() {
        let square = |id: u64, x: f64, paint: Paint| {
            Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0))
        };
        for (second, overlap, wraps) in [(true, false, true), (false, false, false), (false, true, true)] {
            let mut members = [square(1, 0.0, Paint::None), square(2, 10.0, Paint::None)];
            for (n, wrap) in members.iter_mut().zip([true, second]) {
                n.extras_mut().wrap = wrap.then(vectorcraft_doc::TextWrap::default);
            }
            let mut clip = Node::group(NodeId(3), members.map(Arc::new).to_vec());
            clip.extras_mut().clip_intersect = overlap;
            let children = vec![Arc::new(clip), Arc::new(square(4, 0.0, Paint::solid(Color::BLACK)))];
            let mut builder = Builder { counts_wraps: true, ..Default::default() };
            assert!(builder.elem(&Node::new(NodeId(5), NodeKind::Group { children, clip: true })).is_some());
            assert_eq!(builder.wraps, [false, wraps], "{second} {overlap}");
        }
    }

    /// The silhouette covers where fills paint: overlapping outlines that wind opposite ways do not
    /// cancel, an even-odd hole stays open, art in a clip group ends at its clipping path, a
    /// hairline 0.005 pt wide is preserved alone and in a compound, and empty clips and fully
    /// transparent art are left out.
    #[test]
    fn a_silhouette_covers_the_painted_shapes_alone() {
        use craft_geom::{Point, Shape};

        let square = |x: f64, y: f64, size: f64| shapes::rectangle(Rect::new(x, y, x + size, y + size));
        let node = |id: u64, path: PathData, paint: Paint| Node::path(NodeId(id), path, Appearance::basic(paint, Paint::None, 0.0));
        let black = || Paint::solid(Color::BLACK);
        let clip_group = |id: u64, clip: PathData, art: Vec<Node>| {
            let children = std::iter::once(node(id + 1, clip, Paint::None)).chain(art).map(Arc::new).collect();
            Node::new(NodeId(id), NodeKind::Group { children, clip: true })
        };
        let mut backwards = square(10.0, 0.0, 20.0);
        backwards.reverse();
        let mut hollow = square(50.0, 0.0, 30.0);
        hollow.subpaths.extend(square(60.0, 10.0, 10.0).subpaths);
        let mut ring = node(3, hollow, black());
        let NodeKind::Path { rule, .. } = &mut ring.kind else { panic!("expected a path") };
        *rule = FillRule::EvenOdd;
        let mut clear = node(4, square(200.0, 0.0, 20.0), black());
        clear.opacity = 0.0;
        let children = vec![
            Arc::new(node(41, square(280.0, 0.0, 20.0), black())),
            Arc::new(node(42, shapes::rectangle(Rect::new(310.0, 0.0, 310.005, 20.0)), black())),
        ];
        let mut compound = Node::new(NodeId(40), NodeKind::Compound { children, rule: FillRule::NonZero });
        compound.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
        let pattern = || Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let mut clear_pattern = node(50, square(340.0, 0.0, 20.0), pattern());
        clear_pattern.opacity = 0.0;
        let mut clear_group = Node::group(NodeId(60), vec![Arc::new(node(61, square(380.0, 0.0, 20.0), pattern()))]);
        clear_group.opacity = 0.0;
        let mut clear_row = node(70, square(420.0, 0.0, 20.0), pattern());
        clear_row.appearance.fill_mut().unwrap().opacity = 0.0;
        let art = [
            node(1, square(0.0, 0.0, 20.0), black()),
            node(2, backwards, black()),
            ring,
            clear,
            clip_group(10, square(100.0, 0.0, 10.0), vec![node(12, square(100.0, 0.0, 40.0), black())]),
            clip_group(20, square(160.0, 0.0, 20.0), vec![]),
            clip_group(30, square(240.0, 0.0, 10.0), vec![node(32, shapes::rectangle(Rect::new(245.0, 2.0, 245.005, 40.0)), black())]),
            compound,
            clear_pattern,
            clear_group,
            clear_row,
            node(80, square(460.0, 0.0, 20.0), pattern()),
        ];
        let mut builder = Builder::default();
        let elems: Vec<Elem> = art.iter().filter_map(|n| builder.elem(n)).collect();
        let (outline, loose) = builder.silhouette(&elems, 0);
        assert!(loose.is_empty(), "every outline follows its shape");
        let outline = outline.to_bezpath();
        for (x, y, painted, what) in [
            (5.0, 5.0, true, "the first square"),
            (15.0, 5.0, true, "where the two squares overlap"),
            (25.0, 5.0, true, "the backwards square"),
            (55.0, 5.0, true, "the ring"),
            (65.0, 15.0, false, "the ring's hole"),
            (105.0, 5.0, true, "inside the clipping path"),
            (125.0, 5.0, false, "outside the clipping path"),
            (170.0, 5.0, false, "a clipping path without art"),
            (210.0, 5.0, false, "a fill at 0% opacity"),
            (245.0025, 5.0, true, "a hairline inside the clipping path"),
            (245.0025, 30.0, false, "the hairline outside the clipping path"),
            (290.0, 5.0, true, "the compound's square"),
            (310.0025, 5.0, true, "the compound's hairline"),
            (350.0, 5.0, false, "a pattern object at 0% opacity"),
            (390.0, 5.0, false, "a pattern in a group at 0% opacity"),
            (430.0, 5.0, false, "a pattern fill row at 0% opacity"),
            (470.0, 5.0, true, "a visible pattern"),
        ] {
            assert_eq!(outline.winding(Point::new(x, y)) != 0, painted, "{what}");
        }
    }

    /// The outline of painted pixels follows their edges, holes and pixels that touch at a corner
    /// included, and is refused past its limit of corners.
    #[test]
    fn a_painted_outline_follows_pixel_edges_up_to_its_corner_limit() {
        use craft_geom::{Point, Shape};

        let rows = ["###.", "#.#.", "###.", "...#"];
        let mask: Vec<bool> = rows.iter().flat_map(|r| r.bytes()).map(|b| b == b'#').collect();
        let at = Point::new(10.0, 20.0);
        // Four corners around the ring, four around its hole and four around the pixel outside it.
        assert!(painted_outline(&mask, 4, at, 2.0, 11).is_none());
        let outline = painted_outline(&mask, 4, at, 2.0, 12).unwrap().to_bezpath();
        for (y, row) in rows.iter().enumerate() {
            for (x, b) in row.bytes().enumerate() {
                let center = Point::new(11.0 + 2.0 * x as f64, 21.0 + 2.0 * y as f64);
                assert_eq!(outline.winding(center) != 0, b == b'#', "column {x}, row {y}");
            }
        }
        assert_eq!(outline.bounding_box(), Rect::new(10.0, 20.0, 18.0, 28.0));
        assert!(painted_outline(&[false; 16], 4, at, 2.0, 0).unwrap().is_empty());
    }

    /// 1,100 bars across and 1,100 down in one path, half a point wide and half a point apart. The
    /// bars down wind the other way when `opposed`.
    fn crossing_bars(opposed: bool) -> PathData {
        let bar = |i: u32| {
            let at = f64::from(i);
            let across = shapes::rectangle(Rect::new(0.0, at, 1100.0, at + 0.5));
            let mut down = shapes::rectangle(Rect::new(at, 0.0, at + 0.5, 1100.0));
            if opposed {
                down.reverse();
            }
            across.subpaths.into_iter().chain(down.subpaths)
        };
        PathData::new((0..1100).flat_map(bar).collect())
    }

    /// `shown` is one piece of art that shows in `want`, to within 0.01 pt.
    fn assert_shows_in(shown: &[ReplacedArt], want: Rect) {
        assert_eq!(shown.len(), 1);
        let b = shown[0].shown_bounds().unwrap();
        for (at, want) in [(b.x0, want.x0), (b.y0, want.y0), (b.x1, want.x1), (b.y1, want.y1)] {
            assert!((at - want).abs() < 0.01, "{b:?}");
        }
    }

    /// Two sets of 1,100 bars that cross in one path, one set winding the other way, have too many
    /// crossings to resolve: the outline is every bar, all clockwise, so that none cancels where
    /// two cross, by either fill rule. It covers the places where the fill leaves the crossings
    /// open, unless the bars all wind the same way under the non-zero rule.
    #[test]
    fn a_path_too_complex_to_resolve_is_covered_by_its_subpaths() {
        for (opposed, rule, exact) in
            [(true, FillRule::NonZero, false), (true, FillRule::EvenOdd, false), (false, FillRule::NonZero, true), (false, FillRule::EvenOdd, false)]
        {
            let path = crossing_bars(opposed);
            assert!(matches!(po::try_normalize(&path, rule), Err(po::PathOpsError::TooComplex)));
            let outline = clockwise_outline(&path, rule);
            assert_eq!(outline.exact, exact, "opposed {opposed}, {rule:?}");
            assert_eq!(outline.path.subpaths.len(), path.subpaths.len());
            assert!(outline.path.subpaths.iter().all(|sp| sp.closed && sp.signed_area() > 0.0));
        }
        // A contour with a loop each way can cancel others in part.
        let mut looped = crossing_bars(false);
        let points = [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)].map(|(x, y)| craft_geom::Point::new(x + 1200.0, y));
        looped.subpaths.push(SubPath::polyline(&points, true));
        assert!(!clockwise_outline(&looped, FillRule::NonZero).exact);
        let path = crossing_bars(true);
        // Filled with a gradient, the bars show it, and the gaps between them do not.
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut builder = Builder::default();
        assert!(builder.elem(&Node::path(NodeId(1), path, Appearance::basic(gradient, Paint::None, 0.0))).is_some());
        let shown = builder.gradients().concat();
        assert_shows_in(&shown, Rect::new(0.0, 0.0, 1100.0, 1100.0));
        for (page, painted) in [(Rect::new(5.6, 5.1, 5.9, 5.4), true), (Rect::new(5.6, 5.6, 5.9, 5.9), false)] {
            assert_eq!(shown_on(&shown, Some(&[page]), usize::MAX), painted, "{page:?}");
        }
    }

    #[test]
    fn the_fallback_closes_open_contours_with_a_straight_edge() {
        use craft_geom::Shape;

        let mut path = crossing_bars(false);
        let points = [(1200.0, 0.0), (1210.0, 0.0), (1210.0, 10.0), (1200.0, 10.0)].map(|(x, y)| Point::new(x, y));
        path.subpaths.push(SubPath::polyline(&points, false));
        let rule = FillRule::NonZero;
        let fallback = |path: &PathData| {
            assert!(matches!(po::try_unite_all_with(&[(path, rule)], THIN), Err(po::PathOpsError::TooComplex)));
            clockwise_outline(path, rule).path.to_bezpath()
        };
        let straight = fallback(&path);

        let contour = path.subpaths.last_mut().unwrap();
        contour.anchors.first_mut().unwrap().h_in = Point::new(1120.0, 0.0);
        contour.anchors.last_mut().unwrap().h_out = Point::new(1120.0, 10.0);
        let with_handles = fallback(&path);

        // The old curved closing edge would also cover the point to the left of the contour.
        for (point, covered) in [(Point::new(1205.0, 5.0), true), (Point::new(1170.0, 5.0), false)] {
            assert_eq!(straight.winding(point) != 0, covered, "{point:?}");
            assert_eq!(with_handles.winding(point) != 0, covered, "{point:?}");
        }
    }

    /// A rectangle is a box, also with handles on its sides. A path with a curved side is none, even when
    /// it has the bounds and the area of one.
    #[test]
    fn only_a_rectangle_with_straight_sides_is_a_box() {
        let with_top = |out: Point, back: Point| {
            let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
            let anchors = &mut path.subpaths[0].anchors;
            let at = |p: Point| (0..4).find(|&i| anchors[i].p == p).unwrap();
            let (left, right) = (at(Point::ORIGIN), at(Point::new(1.0, 0.0)));
            assert_eq!(right, (left + 1) % 4, "the top side runs to the right");
            anchors[left].h_out = out;
            anchors[right].h_in = back;
            path
        };
        assert!(is_box(&with_top(Point::ORIGIN, Point::new(1.0, 0.0))));
        assert!(is_box(&with_top(Point::new(0.25, 0.0), Point::new(0.75, 0.0))));
        let curved = with_top(Point::new(2.0, 1.0), Point::new(-1.0, 1.0));
        let area = curved.subpaths[0].signed_area().abs();
        assert!((area - curved.bounds().unwrap().area()).abs() <= 1e-9 && !is_box(&curved), "an area of {area}");
    }

    /// The outline of a background stands for the shapes inside it, an equal background included. A shape
    /// that reaches past the background keeps its own outline, and so does each shape when a clipping path
    /// cuts the background.
    #[test]
    fn a_silhouette_leaves_out_the_shapes_inside_a_background() {
        let square = |id: u64, x: f64, size: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, x, x + size, x + size)), look))
        };
        let art = || vec![square(1, 0.0, 100.0), square(2, 10.0, 20.0), square(3, 0.0, 100.0), square(4, 90.0, 20.0)];
        let mut clip = (*square(5, 0.0, 40.0)).clone();
        clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        let clipped = std::iter::once(Arc::new(clip)).chain(art()).collect();
        for (group, contours) in [
            (Node::group(NodeId(10), art()), 2),
            // The square at (90, 90) lies outside the clipping path.
            (Node::new(NodeId(10), NodeKind::Group { children: clipped, clip: true }), 3),
        ] {
            let mut builder = Builder::default();
            let elem = builder.elem(&group).unwrap();
            let (outline, loose) = builder.silhouette(&[elem], 0);
            assert_eq!((outline.subpaths.len(), loose.len()), (contours, 0));
        }
    }

    /// The silhouette of `art`, filled black, in a clip group with the clipping path `clip`.
    fn clipped_silhouette(clip: PathData, art: PathData) -> (PathData, Vec<PathData>) {
        let children = vec![
            Arc::new(Node::path(NodeId(2), clip, Appearance::basic(Paint::None, Paint::None, 0.0))),
            Arc::new(Node::path(NodeId(3), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))),
        ];
        let group = Node::new(NodeId(1), NodeKind::Group { children, clip: true });
        let mut builder = Builder::default();
        let elem = builder.elem(&group).unwrap();
        builder.silhouette(&[elem], 0)
    }

    /// The bars alone have 4 * 1,100 * 1,100 crossing segment pairs, past the intersection budget,
    /// so each bar is clipped on its own: the gaps between them stay open inside the circle.
    #[test]
    fn a_silhouette_too_complex_to_clip_is_clipped_contour_by_contour() {
        use craft_geom::{Point, Shape};

        let bounds = Rect::new(100.0, 100.0, 1000.0, 1000.0);
        let (outline, loose) = clipped_silhouette(shapes::ellipse(bounds), crossing_bars(false));
        assert!(loose.is_empty());
        let extent = outline.bounds().unwrap();
        assert_eq!(extent.union(bounds.inflate(0.01, 0.01)), bounds.inflate(0.01, 0.01));
        let outline = outline.to_bezpath();
        for (x, y, painted, what) in [
            (100.25, 100.25, false, "bars outside the circle"),
            (550.25, 550.75, true, "a bar down"),
            (550.75, 550.25, true, "a bar across"),
            (550.25, 550.25, true, "where two bars cross"),
            (550.75, 550.75, false, "the gap between the bars"),
        ] {
            assert_eq!(outline.winding(Point::new(x, y)) != 0, painted, "{what}");
        }
    }

    /// Bars that cancel where they cross are clipped as whole bars, which covers the crossings, when
    /// 1,080 bars each way meet the clipping path: 4 * 1,080 * 1,080 crossing segment pairs are past
    /// the intersection budget too.
    #[test]
    fn a_silhouette_that_covers_gaps_reports_its_bounds() {
        use craft_geom::{Point, Shape};

        let (outline, loose) = clipped_silhouette(shapes::rectangle(Rect::new(10.0, 10.0, 1090.0, 1090.0)), crossing_bars(true));
        assert_eq!(loose.len(), 1);
        assert_eq!(loose[0].bounds(), outline.bounds());
        assert_ne!(outline.to_bezpath().winding(Point::new(150.25, 150.25)), 0, "where two bars cross");
    }

    /// Bars that cancel where they cross leave the crossings open in a clipping path that few of the
    /// bars meet, and nothing is reported as covering more than the bars paint.
    #[test]
    fn a_silhouette_in_a_small_clipping_path_leaves_the_crossings_open() {
        use craft_geom::{Point, Shape};

        let (outline, loose) = clipped_silhouette(shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), crossing_bars(true));
        assert!(loose.is_empty());
        let outline = outline.to_bezpath();
        for (x, y, painted, what) in [
            (150.25, 150.75, true, "a bar down"),
            (150.75, 150.25, true, "a bar across"),
            (150.25, 150.25, false, "where two bars cross"),
            (150.75, 150.75, false, "the gap between the bars"),
            (250.25, 250.75, false, "a bar outside the clipping path"),
        ] {
            assert_eq!(outline.winding(Point::new(x, y)) != 0, painted, "{what}");
        }
    }

    /// The 1,080 bars each way that meet the art have 4,665,600 crossing segment pairs, past the
    /// intersection budget. The clipping path clips by each bar on its own.
    #[test]
    fn a_clipping_path_too_complex_to_resolve_clips_by_its_contours() {
        use craft_geom::{Point, Shape};

        let (outline, loose) = clipped_silhouette(crossing_bars(false), shapes::rectangle(Rect::new(10.0, 10.0, 1090.0, 1090.0)));
        assert!(loose.is_empty());
        let outline = outline.to_bezpath();
        for (x, y, painted, what) in [
            (550.25, 550.75, true, "a bar down"),
            (550.75, 550.25, true, "a bar across"),
            (550.75, 550.75, false, "the gap between the bars"),
            (5.25, 5.75, false, "a bar past the art"),
        ] {
            assert_eq!(outline.winding(Point::new(x, y)) != 0, painted, "{what}");
        }
    }

    /// Two combs with 1,100 teeth each, one across and one down, are one contour each and have
    /// 4,840,000 crossing segment pairs: the clipping comb stands in for the art, gaps included.
    #[test]
    fn contours_too_complex_to_clip_keep_the_clipping_outline() {
        use craft_geom::{Point, Shape};

        let comb = |down: bool| {
            let tooth = |i: u32| {
                let at = f64::from(2 * i);
                [(2200.0, at), (2200.0, at + 1.0), (1.0, at + 1.0), (1.0, at + 2.0)]
            };
            let points = std::iter::once((0.0, 0.0)).chain((0..1100).flat_map(tooth)).chain([(0.0, 2200.0)]);
            let points: Vec<Point> = points.map(|(x, y)| if down { Point::new(y, x) } else { Point::new(x, y) }).collect();
            PathData::single(SubPath::polyline(&points, true))
        };
        let (outline, loose) = clipped_silhouette(comb(true), comb(false));
        assert_eq!(loose.len(), 1);
        let outline = outline.to_bezpath();
        assert_ne!(outline.winding(Point::new(100.5, 101.5)), 0, "a gap of the art inside a tooth of the clipping path");
        assert_eq!(outline.winding(Point::new(101.5, 100.5)), 0, "a gap of the clipping path");
    }

    /// Gradient bars too complex to resolve show in a clipping path in the parts of them inside it.
    #[test]
    fn gradient_art_too_complex_to_clip_shows_inside_its_clipping_path() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let bars = Node::path(NodeId(3), crossing_bars(false), Appearance::basic(gradient, Paint::None, 0.0));
        let clip = shapes::rectangle(Rect::new(100.0, 100.0, 2000.0, 1000.0));
        let clip = Node::path(NodeId(2), clip, Appearance::basic(Paint::None, Paint::None, 0.0));
        let group = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(bars)], clip: true });
        let mut builder = Builder::default();
        assert!(builder.elem(&group).is_some());
        for shown in [gradient_paths(&group, Default::default()), builder.gradients().concat()] {
            assert_shows_in(&shown, Rect::new(100.0, 100.0, 1100.0, 1000.0));
            for (x, y, painted) in [(200.6, 200.1, true), (200.6, 200.6, false), (50.6, 200.1, false), (200.6, 1050.1, false)] {
                let page = Rect::new(x, y, x + 0.3, y + 0.3);
                assert_eq!(shown_on(&shown, Some(&[page]), usize::MAX), painted, "{page:?}");
            }
        }
    }

    /// The 900 bars across and 1,000 down that a clipping path shows have 3.6 million crossing pairs of
    /// edges. Finding where they show, and that they do, sweeps a small part of those.
    #[test]
    fn finding_where_complex_art_shows_sweeps_few_of_its_crossings() {
        let clip = ClipArea::new(shapes::rectangle(Rect::new(100.0, 100.0, 2000.0, 1000.0)), FillRule::NonZero);
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let shown = clip.cut(vec![ReplacedArt::filling(crossing_bars(false), rule).unwrap()]);
            let ((), pairs) = swept_pairs(|| assert_shows_in(&shown, Rect::new(100.0, 100.0, 1100.0, 1000.0)));
            assert!(pairs > 0 && pairs < 2 * MAX_SHOWN_PAIRS, "{rule:?}: {pairs} pairs for the bounds");
            let (on_page, pairs) = swept_pairs(|| shown_on(&shown, None, usize::MAX));
            assert!(on_page, "{rule:?}");
            assert!(pairs > 0 && pairs < 2 * MAX_SHOWN_PAIRS, "{rule:?}: {pairs} pairs for the page");
        }
    }

    /// Edges whose boxes overlap or touch are counted up to the limit: 4 pairs at the corners of each
    /// bar and 4 where two bars cross. Bars side by side count alike in both directions.
    #[test]
    fn overlapping_edges_are_counted_up_to_a_limit() {
        let bars = |down: bool, count: u32| {
            let bar = |i: u32| {
                let at = f64::from(2 * i);
                shapes::rectangle(if down { Rect::new(at, 0.0, at + 1.0, 9000.0) } else { Rect::new(-9000.0, at, -1.0, at + 1.0) }).subpaths
            };
            PathData::new((0..count).flat_map(bar).collect())
        };
        let mut cross = shapes::rectangle(Rect::new(0.0, 4.0, 10.0, 6.0));
        cross.subpaths.extend(shapes::rectangle(Rect::new(4.0, 0.0, 6.0, 10.0)).subpaths);
        assert_eq!(overlaps_within(&cross, 12), Some(12));
        assert_eq!(overlaps_within(&cross, 11), None);
        let (mut across, down) = (bars(false, 3000), bars(true, 3000));
        assert_eq!(overlaps_within(&across, usize::MAX), Some(12_000));
        assert_eq!(overlaps_within(&down, usize::MAX), Some(12_000));
        // Side by side, one of the two sets stays open in either direction: too many boxes to compare.
        across.subpaths.extend(down.subpaths);
        assert_eq!(overlaps_within(&across, usize::MAX), None);
    }

    /// A clipping path with few crossings is resolved, so a hole in it stays open for art of one
    /// contour and for art of so many contours that each cannot take a sweep of the whole path.
    #[test]
    fn a_shown_clip_with_few_crossings_keeps_its_holes() {
        use craft_geom::{Point, Shape};

        let mut mask = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        mask.subpaths.extend(shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)).subpaths);
        let one = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
        let mut many = one.clone();
        many.subpaths.extend((0..60).flat_map(|i| shapes::rectangle(Rect::new(10.0, 10.0 + f64::from(i), 90.0, 11.0 + f64::from(i))).subpaths));
        for (art, most) in [(&one, MAX_SHOWN_PAIRS), (&many, 100)] {
            let (inside, _) = clipped_pieces(art, &mask, FillRule::EvenOdd, Some(most)).unwrap();
            assert!(inside.exact);
            let inside = inside.path.to_bezpath();
            assert_ne!(inside.winding(Point::new(15.5, 50.5)), 0, "the ring, {most} pairs");
            assert_eq!(inside.winding(Point::new(50.5, 50.5)), 0, "the hole, {most} pairs");
        }
        // With more crossings than the limit, the contours stand in for the path and fill its hole.
        let (covered, _) = clipped_pieces(&one, &mask, FillRule::EvenOdd, Some(7)).unwrap();
        assert!(!covered.exact);
        assert_ne!(covered.path.to_bezpath().winding(Point::new(50.5, 50.5)), 0);
    }

    /// A gradient path with a ring beside bars too complex to resolve does not show in the hole of the
    /// ring, by either fill rule.
    #[test]
    fn gradient_art_too_complex_to_resolve_keeps_a_hole_away_from_its_crossings() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        for fill_rule in [FillRule::EvenOdd, FillRule::NonZero] {
            let mut path = crossing_bars(false);
            path.subpaths.extend(shapes::rectangle(Rect::new(1200.0, 0.0, 1300.0, 100.0)).subpaths);
            let mut hole = shapes::rectangle(Rect::new(1220.0, 20.0, 1280.0, 80.0));
            if fill_rule == FillRule::NonZero {
                hole.reverse();
            }
            path.subpaths.extend(hole.subpaths);
            assert!(matches!(po::try_normalize(&path, fill_rule), Err(po::PathOpsError::TooComplex)));
            let mut art = Node::path(NodeId(3), path, Appearance::basic(gradient.clone(), Paint::None, 0.0));
            let NodeKind::Path { rule, .. } = &mut art.kind else { panic!("expected a path") };
            *rule = fill_rule;
            let art = Arc::new(art);
            for (rect, painted) in [(Rect::new(1230.0, 30.0, 1240.0, 40.0), false), (Rect::new(1205.0, 30.0, 1215.0, 40.0), true)] {
                let clip = Node::path(NodeId(2), shapes::rectangle(rect), Appearance::basic(Paint::None, Paint::None, 0.0));
                let group = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(clip), art.clone()], clip: true });
                assert_eq!(shown_on(&gradient_paths(&group, Default::default()), None, usize::MAX), painted, "{fill_rule:?}");
                let mut builder = Builder::default();
                assert!(builder.elem(&group).is_some());
                assert_eq!(shown_on(&builder.gradients().concat(), None, usize::MAX), painted, "{fill_rule:?}");
            }
        }
    }

    /// A clipping path with a ring beside bars too complex to resolve hides gradient art in the hole
    /// and shows gradient art in the ring, by either fill rule.
    #[test]
    fn clipping_path_too_complex_to_resolve_keeps_a_hole_away_from_its_crossings() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        for fill_rule in [FillRule::EvenOdd, FillRule::NonZero] {
            let mut path = crossing_bars(false);
            path.subpaths.extend(shapes::rectangle(Rect::new(1200.0, 0.0, 1300.0, 100.0)).subpaths);
            let mut hole = shapes::rectangle(Rect::new(1220.0, 20.0, 1280.0, 80.0));
            if fill_rule == FillRule::NonZero {
                hole.reverse();
            }
            path.subpaths.extend(hole.subpaths);
            assert!(matches!(po::try_normalize(&path, fill_rule), Err(po::PathOpsError::TooComplex)));
            let mut clip = Node::path(NodeId(2), path, Appearance::basic(Paint::None, Paint::None, 0.0));
            let NodeKind::Path { rule, .. } = &mut clip.kind else { panic!("expected a path") };
            *rule = fill_rule;
            let clip = Arc::new(clip);
            for (rect, painted) in [(Rect::new(1230.0, 30.0, 1240.0, 40.0), false), (Rect::new(1205.0, 30.0, 1215.0, 40.0), true)] {
                let art = Node::path(NodeId(3), shapes::rectangle(rect), Appearance::basic(gradient.clone(), Paint::None, 0.0));
                let group = Node::new(NodeId(1), NodeKind::Group { children: vec![clip.clone(), Arc::new(art)], clip: true });
                assert_eq!(shown_on(&gradient_paths(&group, Default::default()), None, usize::MAX), painted, "{fill_rule:?}");
                let mut builder = Builder::default();
                assert!(builder.elem(&group).is_some());
                assert_eq!(shown_on(&builder.gradients().concat(), None, usize::MAX), painted, "{fill_rule:?}");
            }
        }
    }

    /// Art wholly outside a clipping path around it, also an outer one, takes no part in the
    /// arrangement. Art that the path shows a part of and art that type runs around keep their outlines.
    #[test]
    fn art_outside_its_clipping_paths_is_left_out() {
        let look = |fill| Appearance::basic(fill, Paint::None, 0.0);
        let square =
            |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 8.0, 8.0)), look(Paint::solid(Color::BLACK))));
        let clip = |id: u64, r: Rect| Arc::new(Node::path(NodeId(id), shapes::ellipse(r), look(Paint::None)));
        let group = |id: u64, children| Node::new(NodeId(id), NodeKind::Group { children, clip: true });
        let inner = group(10, vec![clip(11, Rect::new(0.0, 0.0, 60.0, 8.0)), square(12, 4.0), square(13, 40.0)]);
        // The square at 17 is inside the bounds of the outer path, beside its curve.
        let outer = group(1, vec![clip(2, Rect::new(0.0, 0.0, 24.0, 200.0)), Arc::new(inner), square(3, 17.0), square(4, 90.0)]);
        let build = || {
            let mut builder = Builder::default();
            assert!(builder.elem(&outer).is_some());
            builder
        };
        let (mut builder, mut wraps) = (build(), build());
        let left = |b: &Builder| -> Vec<f64> {
            let paints = (0..b.shapes.len()).filter(|&i| b.shapes[i].path.bounds().is_some_and(|r| (r.width() - 8.0).abs() < 1e-6));
            paints.map(|i| b.shapes[i].path.bounds().unwrap().x0).collect()
        };
        assert_eq!(left(&builder), [4.0, 40.0, 17.0, 90.0]);
        let shapes = builder.shapes.len();
        wraps.wraps.fill(true);

        builder.leave_out_clipped();
        wraps.leave_out_clipped();

        assert_eq!(builder.shapes.len(), shapes, "the shapes keep their places");
        assert_eq!(left(&builder), [4.0], "outside an ellipse's curve or the outer path");
        assert_eq!(left(&wraps), [4.0, 40.0, 17.0, 90.0], "type runs around these");
    }

    #[test]
    fn art_keeps_its_outline_when_the_clip_walk_runs_out_of_work() {
        let mut builder = Builder::default();
        let outer = builder.shape(shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), FillRule::NonZero, Kind::Vector).unwrap();
        builder.clip = Some(outer);
        let inner = builder.shape(shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), FillRule::NonZero, Kind::Vector).unwrap();
        // Reserves the budget for checking the art.
        builder.wraps[inner] = true;
        builder.clip = Some(inner);
        let outline = shapes::rectangle(Rect::new(40.0, 40.0, 50.0, 50.0));
        let art = builder.shape(outline.clone(), FillRule::NonZero, Kind::Vector).unwrap();

        builder.leave_out_clipped_with_budget(1);
        assert_eq!(builder.shapes[art].path, outline);

        builder.leave_out_clipped();
        assert!(builder.shapes[art].path.is_empty());
    }

    /// The silhouette of the art from one shape on has no outline of those before it.
    #[test]
    fn a_silhouette_leaves_out_the_shapes_before_its_first() {
        let square = |id: u64, x: f64| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look)
        };
        let mut builder = Builder::default();
        let elems: Vec<Elem> = [square(1, 0.0), square(2, 20.0)].iter().filter_map(|n| builder.elem(n)).collect();

        let bounds = |first: usize| builder.silhouette(&elems, first).0.bounds().unwrap();

        assert_eq!(bounds(0), Rect::new(0.0, 0.0, 30.0, 10.0));
        assert_eq!(bounds(1), Rect::new(20.0, 0.0, 30.0, 10.0));
    }

    /// The outline that type runs around is that of the bars inside the clipping path, without the gaps
    /// between them.
    #[test]
    fn an_outline_too_complex_to_clip_keeps_its_gaps() {
        use craft_geom::{Point, Shape};

        let bars = Node::path(NodeId(3), crossing_bars(false), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let clip = shapes::rectangle(Rect::new(100.0, 100.0, 2000.0, 1000.0));
        let clip = Node::path(NodeId(2), clip, Appearance::basic(Paint::None, Paint::None, 0.0));
        let group = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(bars)], clip: true });
        let mut builder = Builder::default();
        assert!(builder.elem(&group).is_some());
        let art = (0..builder.shapes.len()).find(|&i| builder.clip_of[i].is_some()).unwrap();
        let outline = builder.clipped_path(art).to_bezpath();
        let winding = |x: f64, y: f64| outline.winding(Point::new(x, y));
        assert_ne!(winding(500.25, 500.75), 0, "a bar inside the clipping path");
        assert_eq!(winding(500.75, 500.75), 0, "a gap between bars");
        assert_eq!(winding(50.25, 500.75), 0, "a bar outside the clipping path");
    }

    /// The hole of a ring clipped through it stays open up to the clipping path, also after the
    /// clip has grown.
    #[test]
    fn a_ring_clipped_by_its_contours_keeps_its_hole() {
        use craft_geom::{Point, Shape};

        let mut ring = shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0));
        let mut hole = shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0));
        hole.reverse();
        ring.subpaths.extend(hole.subpaths);
        let ring = clockwise(ring);
        let mask = shapes::rectangle(Rect::new(-10.0, -10.0, 15.0, 40.0));
        let clipped = clip_by_contours(&ring, &mask, FillRule::NonZero).unwrap();
        assert!(clipped.exact);
        let grown = grown_clip(clipped.path, 0.5, po::Join::Miter).to_bezpath();
        for (x, y, painted, what) in [
            (5.0, 15.0, true, "the ring"),
            (13.0, 5.0, true, "the ring above its hole"),
            (12.0, 15.0, false, "the hole"),
            (14.9, 15.0, false, "the hole next to the clipping path"),
            (25.0, 15.0, false, "the ring outside the clipping path"),
        ] {
            assert_eq!(grown.winding(Point::new(x, y)) != 0, painted, "{what}");
        }
    }

    #[test]
    fn gradients_leave_the_gap_between_contours_open() {
        let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        path.subpaths.extend(shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)).subpaths);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut builder = Builder::default();
        assert!(builder.elem(&Node::path(NodeId(1), path, Appearance::basic(gradient, Paint::None, 0.0))).is_some());
        let shown = builder.gradients().concat();
        for (x, painted) in [(4.0, true), (14.0, false), (24.0, true)] {
            assert_eq!(shown_on(&shown, Some(&[Rect::new(x, 4.0, x + 2.0, 6.0)]), usize::MAX), painted, "{x}");
        }
    }

    #[test]
    fn a_clip_too_complex_to_offset_grows_its_contours() {
        use craft_geom::{Point, Shape};

        let bar = |i: u32| {
            let at = f64::from(i) * 3.0;
            let across = shapes::rectangle(Rect::new(0.0, at, 3300.0, at + 0.5));
            let down = shapes::rectangle(Rect::new(at, 0.0, at + 0.5, 3300.0));
            across.subpaths.into_iter().chain(down.subpaths)
        };
        let mut path = PathData::new((0..1100).flat_map(bar).collect());
        path.subpaths.extend(shapes::rectangle(Rect::new(3400.0, 0.0, 3420.0, 20.0)).subpaths);
        let mut hole = shapes::rectangle(Rect::new(3405.0, 5.0, 3415.0, 15.0));
        hole.reverse();
        path.subpaths.extend(hole.subpaths);
        let path = clockwise(path);
        assert!(matches!(po::try_offset_path(&path, 0.5, po::Join::Miter, 4.0), Err(po::PathOpsError::TooComplex)));
        let grown = grown_clip(path, 0.5, po::Join::Miter).to_bezpath();
        assert_ne!(grown.winding(Point::new(-0.25, 0.25)), 0);
        assert_eq!(grown.winding(Point::new(1.75, 1.75)), 0);
        assert_ne!(grown.winding(Point::new(3405.25, 10.0)), 0);
        assert_eq!(grown.winding(Point::new(3410.0, 10.0)), 0);
    }

    /// One contour that runs 2,100 times across and 2,100 times down crosses itself too often to
    /// resolve: its bounds cover it.
    #[test]
    fn a_contour_too_complex_to_resolve_is_covered_by_its_bounds() {
        use craft_geom::Point;

        let lines = |down: bool| {
            (0..2100u32).flat_map(move |i| {
                let at = f64::from(i);
                let ends = if i % 2 == 0 { [0.0, 2100.0] } else { [2100.0, 0.0] };
                ends.map(|e| if down { Point::new(at, e) } else { Point::new(e, at) })
            })
        };
        let path = PathData::single(SubPath::polyline(&lines(false).chain(lines(true)).collect::<Vec<_>>(), true));
        let outline = clockwise_outline(&path, FillRule::NonZero);
        assert!(!outline.exact);
        assert_eq!(outline.path.subpaths.len(), 1);
        assert_eq!(outline.path.subpaths[0].anchors.len(), 4);
        assert_eq!(outline.path.bounds(), path.bounds());
    }

    #[test]
    fn flatten_contour_guides_do_not_contribute_arrangement_shapes() {
        let mut n = contour_path();
        assert!(Builder::default().elem(&n).is_some());
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("expected a path") };
        *guide = true;
        let mut builder = Builder::default();
        assert!(builder.elem(&n).is_none());
        assert!(builder.shapes.is_empty());
        assert!(gradient_paths(&n, Default::default()).is_empty());
    }

    #[test]
    fn flatten_contour_group_keeps_its_painted_band_and_warning_extent() {
        let mut child = contour_path();
        let mut group = Node::group(NodeId(2), vec![]);
        group.appearance = child.appearance.clone();
        child.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let plain = child.visual_bounds().unwrap();
        group.children_mut().unwrap().push(Arc::new(child));
        let extent = reach(&group).unwrap();
        let warning = gradient_paths(&group, Default::default())[0].shown_bounds().unwrap();
        assert!(extent.x0 < plain.x0 - 15.0, "{extent:?}");
        assert_eq!(warning, extent);
    }

    #[test]
    fn gradient_warning_footprints_add_up_effects_that_run_on_each_other() {
        let effect = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let (far, near) = (serde_json::json!({"distortion": 20}), serde_json::json!({"distortion": 10}));
        let edges = serde_json::json!({"edgeWidth": 1, "smoothness": 1});
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let child = Node::path(NodeId(1), square, Appearance::basic(gradient, Paint::None, 0.0));
        let grown = |on_fill: Vec<vectorcraft_doc::Effect>, on_group: Vec<vectorcraft_doc::Effect>, grid: effects::PixelGrid| {
            let mut group = Node::group(NodeId(2), vec![Arc::new(child.clone())]);
            if !on_fill.is_empty() {
                group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
                if let super::super::AppearanceItem::Fill(fill) = &mut group.appearance.items[0] {
                    fill.effects = on_fill;
                }
            }
            group.appearance.effects = on_group;
            // In tenths of a point, coarser than the smallest pixels effects run on.
            (-10.0 * gradient_paths(&group, grid)[0].shown_bounds().unwrap().x0).round()
        };
        // Glass takes colors from up to 3 pt a step of Distortion away.
        let fine = effects::PixelGrid { px: 0.0, line: 1.0 };
        let glass = |p: &serde_json::Value| effect("distort.glass", p.clone());
        assert_eq!(grown(vec![], vec![glass(&far), glass(&near)], fine), 900.0, "two effects of the group");
        assert_eq!(grown(vec![glass(&near)], vec![glass(&far)], fine), 600.0, "an effect of its fill leaves the gradient alone");
        // Half of the line and of the square, the pixel beside the line and the one the art's edge
        // covers in part (7 pt), and the coverage up to 2.5 pixels each way from there (10.6 pt).
        let edges = effect("stylize.glowingEdges", edges);
        let coarse = effects::PixelGrid { px: 3.0, line: 1.0 };
        assert_eq!(grown(vec![], vec![edges.clone()], coarse), 176.0);
        // Before a Rasterize it runs on the image's pixels, which take in one more at their end.
        let rasterize = effect("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 24}));
        assert_eq!(grown(vec![], vec![edges.clone(), rasterize.clone()], fine), 206.0);
        // After it, on those the art is drawn in: 1 pt around the 3 pt the image takes in.
        assert_eq!(grown(vec![], vec![rasterize.clone(), edges.clone()], fine), 40.0);
        // One inside the art that the Rasterize draws runs on the image's too.
        let mut inner = Node::group(NodeId(2), vec![Arc::new(child.clone())]);
        inner.appearance.effects = vec![edges];
        let mut outer = Node::group(NodeId(3), vec![Arc::new(inner)]);
        outer.appearance.effects = vec![rasterize];
        let warned = gradient_paths(&outer, fine)[0].shown_bounds().unwrap();
        assert!((warned.x0 + 10.0 + 7.5 * std::f64::consts::SQRT_2).abs() < 1e-3, "{warned:?}");
        // Glass without distortion takes no colors from elsewhere.
        assert_eq!(grown(vec![], vec![effect("distort.glass", serde_json::json!({"distortion": 0}))], coarse), 0.0);
        // Unsharp Mask changes the colors beside the gradient: as far as three radii, a pixel at least.
        let unsharp = |radius: f64| effect("sharpen.unsharpMask", serde_json::json!({"radius": radius}));
        assert_eq!(grown(vec![], vec![unsharp(0.5)], coarse), 30.0);
        assert_eq!(grown(vec![], vec![unsharp(4.0)], coarse), 120.0);
        // The tones of the gradient bend Craquelure's cracks and light its surface 11.9 pt away, and the
        // two steps narrower than a pixel read 1 and 0.6 pt more.
        assert_eq!(grown(vec![], vec![effect("texture.craquelure", serde_json::json!({"crackSpacing": 5}))], coarse), 135.0);
        assert_eq!(grown(vec![], vec![effect("texture.craquelure", serde_json::json!({"crackDepth": 0}))], coarse), 0.0, "without depth");
        // Feather fades the gradient without taking its colors elsewhere.
        assert_eq!(grown(vec![], vec![effect("stylize.feather", serde_json::json!({"radius": 0.5}))], coarse), 0.0);
    }

    #[test]
    fn the_effects_on_a_large_object_run_on_larger_pixels() {
        let glass = vectorcraft_doc::Effect { id: "distort.glass".into(), params: serde_json::json!({}), visible: true };
        let (glass, fine) = (effects::raster_effects(&[glass]), effects::PixelGrid { px: 0.25, line: 1.0 });
        let px = |side: f64| effects_grid(&glass, Rect::new(0.0, 0.0, side, side), fine).px;
        assert_eq!(px(100.0), 0.25);
        assert!(px(8000.0) > 2.0, "{} pt", px(8000.0));
        assert_eq!(effects_grid(&[], Rect::new(0.0, 0.0, 8000.0, 8000.0), fine), fine);
    }
}
