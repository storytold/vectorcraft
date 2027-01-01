//! What a group of overlapping objects becomes: opaque objects that stay whole, regions of one paint
//! each, and images of the rest.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use vectorcraft_doc::cancel::{self, Cancelled};
use vectorcraft_doc::overprint::DiscardWhite;

use super::{
    Area, Filled, RegionFill, Regions, Staying, changes_look, clips_count, covers_part_of, every_region, raster_scale, region_filled, replaces,
    shown_in,
};
use crate::analysis::{Blocks, finite, overlapping, reach};
use crate::compose::{Builder, Elem, SpotInks, WholeOutlines, is_box};
use crate::options::FlattenOptions;
use crate::reach::{ClipReach, REACH};
use crate::replaced::{ClipArea, ReplacedArt};
use crate::{Arc, FillRule, MAX_PIXELS, Node, PathData, Rect, effects, po, shapes};

/// The most boxes that are looked at to find which shapes of a group reach each other. A group that
/// takes more is not divided.
const CONTACT_WORK: usize = 1 << 28;

/// The most lines that the outlines of the dividers of one group have together ([`Division`]). The
/// others count with their whole boxes.
const CONTACT_LINES: usize = 1 << 19;

/// A group without a region limit is divided before the regions of all its art are made when it has more
/// shapes than this.
const MANY_SHAPES: usize = 1 << 12;

/// The fewest and the most regions that a divided group can have before some of its areas become images
/// as they are, in a group with a region limit.
const DIVIDED_REGIONS: (usize, usize) = (1 << 17, 1 << 20);

/// The most images of one group.
const MAX_PICTURES: usize = 1 << 8;

/// The most shapes that all the images of one group draw, when each draws all of its art.
const PICTURE_WORK: usize = 1 << 22;

/// The most region visits and path anchors that the images of a group take to grow into regions.
const GROWTH_WORK: usize = 1 << 28;

/// A group to flatten, and how its document draws it.
pub(super) struct Art<'a> {
    /// Its objects as they composite, in paint order.
    pub(super) plain: &'a [&'a Node],
    /// What of it stays in the output under what replaces the rest.
    pub(super) stays: &'a Staying,
    /// Whether its objects are elements of a knockout page.
    pub(super) page_knockout: bool,
    /// What the wrap objects among its objects from this one on become is marked as theirs, nothing with
    /// `None`.
    pub(super) wraps_from: Option<usize>,
    /// The spot inks that composite on plates of their own.
    pub(super) spots: Option<SpotInks<'a>>,
    /// Whether the document is in CMYK.
    pub(super) cmyk: bool,
    /// The pixels it is drawn in.
    pub(super) grid: effects::PixelGrid,
    /// Whether its images are clipped to the art with Clip Complex Regions off too.
    pub(super) clip_art: bool,
    /// The names of the swatches that print a spot ink.
    pub(super) spot_swatches: &'a HashSet<String>,
    /// Which overprinting fills leave the inks below them ([`Builder::overprints`]).
    pub(super) overprints: Option<DiscardWhite>,
    /// Whether it is one block of type, whose regions are put together line by line.
    pub(super) type_block: bool,
}

/// What a group becomes.
#[derive(Default)]
pub(super) struct FlatGroup {
    /// Its regions and the objects that stay whole, in paint order.
    pub(super) regions: Regions,
    /// Where its images go, under the regions.
    pub(super) areas: Vec<Area>,
    /// The outlines of the parts of wrap objects that opaque art covers ([`Builder::leave_out_hidden`]).
    pub(super) covered: Vec<PathData>,
    /// The regions where art in a spot ink is in process inks all the same.
    pub(super) mixed: Vec<PathData>,
    /// Where a knockout erases art.
    pub(super) erased: Vec<ReplacedArt>,
    /// The nodes whose whole regions are all that they show.
    pub(super) whole: HashSet<*const Node>,
}

/// What replaces the objects of `art`. `None` when they paint nothing, and when the operation is
/// canceled.
pub(super) fn flatten_group(art: Art<'_>, o: &FlattenOptions) -> Option<FlatGroup> {
    flatten_group_within(art, o, CONTACT_WORK)
}

/// [`flatten_group`] of a group that is divided only when that takes no more than `work`
/// ([`CONTACT_WORK`]).
pub(super) fn flatten_group_within(art: Art<'_>, o: &FlattenOptions, work: usize) -> Option<FlatGroup> {
    let Art { plain, stays, page_knockout, wraps_from, spots, cmyk, grid, clip_art, spot_swatches, overprints, type_block } = art;
    let see_through_images = o.no_transparency.as_ref();
    let clip_fills: HashSet<*const Node> = stays.fills.iter().map(Arc::as_ptr).collect();
    let staying: HashSet<*const Node> =
        stays.objects.iter().map(Arc::as_ptr).chain(plain.iter().take(stays.nodes).map(|n| std::ptr::from_ref(*n))).collect();
    let mut b = Builder { cmyk, grid, see_through_images, spots, spot_swatches: Some(spot_swatches), overprints, ..Default::default() };
    b.clip_fills = Some(&clip_fills);
    b.staying = Some(&staying);
    b.node_shapes = Some(vec![]);
    let elems = plain.iter().enumerate().filter_map(|(k, n)| {
        b.counts_wraps = wraps_from.is_some_and(|first| k >= first);
        b.elem(n)
    });
    let elems = Elem::on_page(elems.collect(), page_knockout);
    if b.shapes.is_empty() {
        return None;
    }
    // Art outside its clipping paths shows nowhere either.
    if clips_count() {
        b.leave_out_clipped();
    }
    // Art that opaque art covers shows nowhere: its outline would only cut what covers it.
    let covered = b.leave_out_hidden(&elems);
    let group = Group::new(&b, &elems, (stays, clip_art), o, work);
    let flat = if group.changes() { group.flatten(plain, type_block).ok()? } else { FlatGroup::default() };
    Some(FlatGroup { covered, ..flat })
}

/// The art of a group, as [`Builder`] has it.
struct Group<'a, 'b> {
    b: &'a Builder<'b>,
    elems: &'a [Elem],
    stays: &'a Staying,
    /// [`Art::clip_art`].
    clip_art: bool,
    o: &'a FlattenOptions,
    /// The most boxes that are looked at to divide it, [`CONTACT_WORK`].
    work: usize,
    /// Per shape, whether it paints ([`Builder::painting`]).
    paints: Vec<bool>,
    /// Per shape, whether it leaves something in the output. Art without opacity paints nothing, but in
    /// the document type still runs around its image.
    leaves: Vec<bool>,
    /// Per shape, whether it can erase art and paint nothing there ([`Builder::erasing`]).
    erasing: Vec<bool>,
    /// Per shape, whether it stays in the document.
    kept: Vec<bool>,
}

/// How the shapes of a group divide it.
///
/// A solid shape hides the art below it and has a paint of its own. Each other shape that paints or
/// erases is a divider: it splits the art that it touches into regions. Dividers whose boxes touch,
/// directly or through others, make an area.
struct Division {
    /// Per shape, the box it shows in ([`Builder::shown_boxes`]).
    boxes: Vec<Option<Rect>>,
    /// The solid shapes, each at its place among all the shapes.
    solids: Vec<Option<Solid>>,
    /// The dividers, ascending. The fills of clipping paths that stay in the document are among them,
    /// solid ones too: the objects that they cover do not show.
    dividers: Vec<usize>,
    /// Per shape, the area it is in, when it is a divider.
    area: Vec<Option<usize>>,
    /// The dividers of each area. Each of those fills has an area of its own, after the others.
    areas: Vec<Vec<usize>>,
    /// How many areas there are without those of the fills.
    replaced: usize,
    /// Per shape, whether it is the clipping path around another one.
    clips: Vec<bool>,
    /// Whether a solid shape does not stay in the document.
    solid: bool,
    /// Whether part of a wrap object shows in the group.
    wraps: bool,
    /// Whether it has too many shapes to make the regions of all of them first.
    many: bool,
}

/// A solid shape's paint.
struct Solid {
    fill: RegionFill,
    /// It is in process colors though a kept spot ink paints it.
    mixed: bool,
}

/// Which dividers reach which shapes.
struct Contact {
    /// Per shape, whether a divider over it reaches it.
    over: Vec<bool>,
    /// The shapes that dividers of areas in one image reach from above, with these dividers.
    boxed: HashMap<usize, Vec<usize>>,
    /// Per area, how many shapes its dividers reach from above.
    reached: Vec<usize>,
    /// Whether no divider reaches some solid shape that does not stay in the document.
    lone: bool,
}

/// The shapes of a divided group that stay whole, and those that it makes regions of.
struct Cut {
    /// Per shape, its outline when it stays whole.
    whole: Vec<Option<PathData>>,
    /// The shapes that the boxes of areas in one image cut. The image shows the rest of them.
    parts: BTreeSet<usize>,
    /// Per shape, whether it is in the arrangement.
    arranged: Vec<bool>,
    /// The outlines of the arranged shapes that the boxes of areas in one image cut.
    outlines: HashMap<usize, PathData>,
}

/// What shows on top in a region of a divided group.
enum Top {
    Nothing,
    /// A solid shape.
    Solid(usize),
    /// A divider of area `area`, over the solid shape `from`, or over art from the first shape on.
    Divider {
        area: usize,
        from: usize,
    },
}

/// What the regions of a group become.
#[derive(Default)]
struct Sorted {
    /// The regions that have a paint, and the objects that stay whole.
    painted: Vec<Painted>,
    /// The regions that need an image.
    complex: Vec<usize>,
    /// The regions of each area that the raster/vector balance rasterizes.
    over: Vec<Vec<usize>>,
    /// Where a knockout erases art. An image has no pixels there, so these count apart from it.
    erased: Vec<ReplacedArt>,
}

/// A region or an object with a paint.
struct Painted {
    path: PathData,
    bounds: Option<Rect>,
    fill: RegionFill,
    /// It is in process colors though a kept spot ink paints it.
    mixed: bool,
    /// Where it comes in the paint order.
    place: usize,
    /// The region it is, when an image that covers part of it takes it in.
    region: Option<usize>,
}

impl Painted {
    /// Whether this region covers part of the image, within the work left for path operations.
    fn covers_image(&self, bounds: Rect, rect: Rect, work: &mut usize) -> bool {
        if *work == 0 || bounds.intersect(rect).area() <= 0.0 {
            return false;
        }
        if rect.contains_rect(bounds) {
            return true;
        }
        let Some(left) = work.checked_sub(self.path.anchor_count()) else {
            *work = 0;
            return false;
        };
        *work = left;
        covers_part_of(&self.path, FillRule::NonZero, rect)
    }
}

/// An image to make, and what it holds.
struct Picture {
    rect: Rect,
    /// The regions in it.
    regions: Vec<usize>,
    /// The shapes in it that have no regions there: the dividers of an area in one image and the shapes
    /// that their boxes cut.
    shapes: Vec<usize>,
    /// The raster/vector balance rasterizes an area in it ([`Area::whole`]).
    whole: bool,
    /// It is drawn at line-art resolution.
    line_art: bool,
    /// Its rectangle can cover parts of regions that it has not looked at.
    grown: bool,
}

impl Picture {
    /// The image of the regions `held`. `None` when they have no extent.
    fn of(regions: &[po::Region], held: Vec<usize>, whole: bool, line_art: bool) -> Option<Self> {
        let rect = held.iter().filter_map(|&k| regions[k].path.bounds()).reduce(|a, b| a.union(b))?;
        Some(Self { rect, regions: held, shapes: vec![], whole, line_art, grown: true })
    }

    /// One image of what the two hold.
    fn with(mut self, other: Self) -> Self {
        self.rect = self.rect.union(other.rect);
        self.regions.extend(other.regions);
        self.shapes.extend(other.shapes);
        self.whole |= other.whole;
        self.line_art |= other.line_art;
        self.grown = true;
        self
    }

    /// The resolution that this image asks for.
    fn ppi(&self, o: &FlattenOptions) -> f64 {
        (if self.line_art { o.line_art_ppi } else { o.gradient_ppi }).max(1.0)
    }

    /// Takes in those of `painted` that its rectangle covers part of, while it has work left.
    fn take_in(&mut self, painted: &mut Vec<Painted>, work: &mut usize) -> Result<(), Cancelled> {
        while *work > 0 && std::mem::take(&mut self.grown) {
            cancel::check()?;
            let Some(left) = work.checked_sub(painted.len()) else {
                *work = 0;
                break;
            };
            *work = left;
            let rect = self.rect;
            painted.retain(|p| {
                let Some((region, b)) = p.region.zip(p.bounds) else { return true };
                if !p.covers_image(b, rect, work) {
                    return true;
                }
                self.regions.push(region);
                self.rect = self.rect.union(b);
                self.grown |= self.rect != rect;
                self.line_art = true;
                false
            });
        }
        Ok(())
    }
}

/// `pictures`, at most `most` of them: those whose centers lie in the same cell of a grid are joined.
fn by_cell(pictures: Vec<Picture>, most: usize) -> Vec<Picture> {
    let Some(all) = pictures.iter().map(|p| p.rect).reduce(|a, b| a.union(b)) else { return pictures };
    let side = most.isqrt().max(1);
    let cell = |at: f64, size: f64| ((at / size * side as f64) as usize).min(side - 1);
    let mut cells: BTreeMap<(usize, usize), Picture> = BTreeMap::new();
    for p in pictures {
        let c = p.rect.center() - all.origin();
        let key = (cell(c.y, all.height()), cell(c.x, all.width()));
        let p = match cells.remove(&key) {
            Some(before) => before.with(p),
            None => p,
        };
        cells.insert(key, p);
    }
    cells.into_values().collect()
}

/// The highest resolution (ppi) at which `pictures`, the images of a group, have at most [`MAX_PIXELS`]
/// together. One image alone has a limit of its own ([`raster_scale`]).
fn most_ppi(pictures: &[Picture]) -> f64 {
    /// The most pixels that an image is wider and higher than its area: it is drawn a pixel larger on
    /// each side and rounded up to whole pixels.
    const MORE: f64 = 4.0;
    if pictures.len() < 2 {
        return f64::INFINITY;
    }
    let (mut sides, mut area) = (0.0, 0.0);
    for p in pictures {
        // It can also go under the regions beside it.
        let (width, height) = (p.rect.width() + 2.0 * REACH, p.rect.height() + 2.0 * REACH);
        sides += width + height;
        area += width * height;
    }
    // At `s` pixels a point they have area·s² + MORE·sides·s + MORE²·count.
    let left = (MAX_PIXELS - MORE * MORE * pictures.len() as f64).max(1.0);
    let linear = MORE * sides;
    72.0 * 2.0 * left / (linear + (linear * linear + 4.0 * area * left).sqrt())
}

impl Area {
    /// An image of `rect` at `ppi` that nothing clips and that has nothing to warn of.
    pub(super) fn of(rect: Rect, ppi: f64) -> Self {
        Self {
            rect,
            ppi,
            clip: None,
            outlines_art: false,
            whole: false,
            gradients: vec![],
            gapped: vec![],
            loose: vec![],
            undecoded: vec![],
            undecoded_anywhere: false,
            replaced: vec![],
            wraps: false,
        }
    }
}

impl<'a, 'b> Group<'a, 'b> {
    fn new(b: &'a Builder<'b>, elems: &'a [Elem], (stays, clip_art): (&'a Staying, bool), o: &'a FlattenOptions, work: usize) -> Self {
        let paints = b.painting(elems);
        let leaves = paints.iter().zip(&b.wraps).map(|(paints, wraps)| *paints || (o.in_layers && *wraps)).collect();
        // The shapes of the art that stays come first.
        let kept = b.clip_fill.iter().enumerate().map(|(i, fill)| *fill || i < b.staying_shapes).collect();
        Self { b, elems, stays, clip_art, o, work, paints, leaves, erasing: b.erasing(elems), kept }
    }

    /// Whether something replaces art of the group: some of it leaves something in the output, and some
    /// that does not stay paints or erases art.
    fn changes(&self) -> bool {
        let changes = |i: usize| !self.kept[i] && (self.leaves[i] || self.erasing[i]);
        self.leaves.contains(&true) && (0..self.kept.len()).any(changes)
    }

    /// What replaces the group, whose objects are `plain`.
    ///
    /// The regions of all the art replace it when it has few shapes, all of them meet and each region has
    /// a paint. Otherwise the group is divided ([`Self::divided`]) if it can be.
    fn flatten(&self, plain: &[&Node], type_block: bool) -> Result<FlatGroup, Cancelled> {
        // An image of all the art that nothing clips needs no regions.
        if self.o.balance <= 0.0 && !self.o.clip_complex_regions {
            return Ok(self.in_one_image(plain));
        }
        let division = self.division(type_block)?;
        let first = division.as_ref().is_some_and(|(d, contact)| d.many || contact.lone);
        if let Some((d, contact)) = division.as_ref().filter(|_| first)
            && let Some(flat) = self.divided(d, contact)?
        {
            return Ok(flat);
        }
        // The build stops at the first region past the limit. An arrangement that failed has no regions.
        let regions = match self.o.region_limit().filter(|_| !every_region()) {
            Some(limit) => po::regions_within(&self.b.shapes, limit).unwrap_or_default(),
            None => po::regions(&self.b.shapes),
        };
        let all = regions.is_empty() || self.o.rasterize_all(regions.len());
        let sorted = (!all).then(|| self.sorted(&regions));
        let divides = |d: &Division| sorted.as_ref().is_none_or(|sorted| !sorted.complex.is_empty() && d.solid && !d.wraps);
        if let Some((d, contact)) = division.as_ref().filter(|(d, _)| !first && divides(d))
            && let Some(flat) = self.divided(d, contact)?
        {
            return Ok(flat);
        }
        match sorted {
            Some(sorted) => self.finished(&regions, sorted, vec![]),
            None if regions.is_empty() => Ok(self.in_one_image(plain)),
            None => Ok(self.in_one_image_of(&regions, plain)),
        }
    }

    /// Where the objects `plain` can paint that do not stay.
    fn extent(&self, plain: &[&Node]) -> Option<Rect> {
        let all = plain.iter().skip(self.stays.nodes).filter_map(|n| reach(n)).reduce(|a, b| a.union(b))?;
        Some(self.stays.others.map_or(all, |others| all.intersect(others)))
    }

    /// One image of all the art of `plain` that does not stay, made without its regions. An opaque image,
    /// and one that is clipped to the art, is clipped to the outlines of the art. Art without an area
    /// then paints nothing.
    fn in_one_image(&self, plain: &[&Node]) -> FlatGroup {
        let (b, o) = (self.b, self.o);
        let outlined = self.clip_art || o.clips_opaque_images();
        let (silhouette, loose) = outlined.then(|| b.silhouette(self.elems, b.staying_shapes)).unzip();
        if silhouette.as_ref().is_some_and(PathData::is_empty) {
            return FlatGroup::default();
        }
        let erased = b.erased_areas(self.elems, &self.erasing, silhouette.as_ref());
        let replaced = match &silhouette {
            Some(outline) => ReplacedArt::filling(outline.clone(), FillRule::NonZero).into_iter().collect(),
            None => b.replaced(&self.leaves.iter().zip(&self.kept).map(|(leaves, kept)| *leaves && !*kept).collect::<Vec<_>>()),
        };
        let area = self.extent(plain).map(|rect| Area {
            // The image can show art that stays too, which its clip leaves out.
            outlines_art: silhouette.is_some() && b.staying_shapes == 0 && self.stays.nodes == 0,
            clip: silhouette,
            whole: true,
            gradients: b.gradients().into_iter().flatten().collect(),
            gapped: if o.clips_opaque_images() { b.gapped_bounds(self.elems) } else { vec![] },
            loose: loose.unwrap_or_default(),
            replaced,
            wraps: b.wraps.contains(&true),
            ..Area::of(rect, o.line_art_ppi)
        });
        FlatGroup { areas: area.into_iter().collect(), erased, ..Default::default() }
    }

    /// One image of `regions`, those of all the art, of which `plain` are the objects.
    fn in_one_image_of(&self, regions: &[po::Region], plain: &[&Node]) -> FlatGroup {
        let mut sorted = Sorted::default();
        for (k, r) in self.replaced(regions) {
            self.sort(&mut sorted, (k, r), if self.leaves_some(r) { Filled::Complex } else { Filled::Nothing }, 0);
        }
        let held = sorted.complex;
        let rect = if held.is_empty() { None } else { self.extent(plain) };
        let picture = rect.map(|rect| Picture { rect, regions: held, shapes: vec![], whole: true, line_art: true, grown: false });
        FlatGroup { areas: self.areas(regions, picture.into_iter().collect()), erased: sorted.erased, ..Default::default() }
    }

    /// Those of `regions` that flat art replaces, each with its place: where only art that stays shows,
    /// nothing replaces it.
    fn replaced<'r>(&self, regions: &'r [po::Region]) -> impl Iterator<Item = (usize, &'r po::Region)> {
        let none_stays = !self.kept.contains(&true);
        let replaced = move |r: &po::Region| none_stays || replaces(self.b, (&self.kept, &self.leaves, &self.erasing), &r.sources);
        regions.iter().enumerate().filter(move |(_, r)| replaced(r))
    }

    /// Whether a shape in region `r` leaves something in the output.
    fn leaves_some(&self, r: &po::Region) -> bool {
        r.sources.iter().any(|&i| self.leaves[i])
    }

    /// What `regions`, those of all the art, become.
    fn sorted(&self, regions: &[po::Region]) -> Sorted {
        let mut sorted = Sorted::default();
        for (k, r) in self.replaced(regions) {
            let fill = if self.leaves_some(r) { self.filled(&r.sources, &r.path) } else { Filled::Nothing };
            self.sort(&mut sorted, (k, r), fill, 0);
        }
        sorted
    }

    /// What the region `path` of the art of `sources` becomes.
    fn filled(&self, sources: &[usize], path: &PathData) -> Filled {
        region_filled(self.b, self.elems, &self.leaves, sources, path, self.o)
    }

    /// Adds region `r`, at place `k` among the regions, to `sorted` as what it becomes. `place` is its
    /// place in the paint order. One that does not hide what is under it goes under all the others,
    /// which lie beside it or over it.
    fn sort(&self, sorted: &mut Sorted, (k, r): (usize, &po::Region), fill: Filled, place: usize) {
        let (fill, mixed) = match fill {
            Filled::Paint(fill) => {
                let changes = changes_look(self.b, self.elems, &r.sources, &fill.paint);
                (RegionFill { changes, ..fill }, false)
            }
            Filled::Mixed(fill) => (RegionFill { changes: true, ..fill }, true),
            Filled::Nothing => return self.erase(sorted, r),
            Filled::Complex => {
                sorted.complex.push(k);
                return self.erase(sorted, r);
            }
        };
        let fill = RegionFill { wraps: self.b.region_wraps(&r.sources), ..fill };
        let place = if fill.covers() { place } else { 0 };
        sorted.painted.push(Painted { path: r.path.clone(), bounds: r.path.bounds(), fill, mixed, place, region: Some(k) });
    }

    /// Adds region `r` to the places of `sorted` where a knockout erases art, if one does there.
    fn erase(&self, sorted: &mut Sorted, r: &po::Region) {
        sorted.erased.extend(self.b.erased_region(&self.erasing, &self.paints, &r.sources, &r.path));
    }

    /// The regions and objects of `sorted` in paint order and the images of the rest, `boxed` among them.
    fn finished(&self, regions: &[po::Region], mut sorted: Sorted, boxed: Vec<Picture>) -> Result<FlatGroup, Cancelled> {
        let pictures = self.pictures(regions, &mut sorted, boxed)?;
        let areas = self.areas(regions, pictures);
        let Sorted { mut painted, erased, .. } = sorted;
        painted.sort_by_key(|p| p.place);
        let mixed = painted.iter().filter(|p| p.mixed).map(|p| p.path.clone()).collect();
        let regions = painted.into_iter().map(|p| (p.path, p.fill)).collect();
        Ok(FlatGroup { regions, areas, erased, mixed, ..Default::default() })
    }

    /// The images of what `sorted` has no paint for, and those of `boxed`. Regions that lie together are
    /// in one image. An image without Clip Complex Regions takes in the regions of `sorted` that it
    /// covers part of.
    fn pictures(&self, regions: &[po::Region], sorted: &mut Sorted, boxed: Vec<Picture>) -> Result<Vec<Picture>, Cancelled> {
        let over = std::mem::take(&mut sorted.over).into_iter().filter_map(|held| Picture::of(regions, held, true, true));
        let complex = std::mem::take(&mut sorted.complex).into_iter().filter_map(|k| {
            let sources = &regions[k].sources;
            let line_art = sources.iter().any(|&i| shown_in(self.b, i, sources) && !self.b.kinds[i].is_gradient());
            Picture::of(regions, vec![k], false, line_art)
        });
        let mut pictures = self.joined(over.chain(complex).chain(boxed).collect())?;
        let most = (PICTURE_WORK / self.b.shapes.len().max(1)).clamp(1, MAX_PICTURES);
        if pictures.len() > most {
            pictures = by_cell(pictures, most);
        }
        let mut work = GROWTH_WORK;
        loop {
            if !self.o.clip_complex_regions {
                for p in &mut pictures {
                    p.take_in(&mut sorted.painted, &mut work)?;
                }
            }
            let before = pictures.len();
            pictures = self.joined(pictures)?;
            if pictures.len() == before {
                return Ok(pictures);
            }
        }
    }

    /// `pictures` with those joined that come so near each other that their pixels could overlap, at the
    /// resolution that `pictures` have together ([`most_ppi`]).
    fn joined(&self, pictures: Vec<Picture>) -> Result<Vec<Picture>, Cancelled> {
        let most = most_ppi(&pictures);
        // An image is drawn a pixel larger on each side, in whole pixels, and one that nothing clips can
        // reach under the regions beside it.
        let under = if self.o.clip_complex_regions { 0.0 } else { REACH };
        let around = |p: &Picture| {
            let margin = 2.0 / raster_scale(p.rect, p.ppi(self.o).min(most)) + under;
            Some(p.rect.inflate(margin, margin))
        };
        let groups = overlapping(&pictures.iter().map(around).collect::<Vec<_>>())?;
        let mut pictures: Vec<Option<Picture>> = pictures.into_iter().map(Some).collect();
        let together = |group: Vec<usize>| group.into_iter().filter_map(|i| pictures[i].take()).reduce(Picture::with);
        Ok(groups.into_iter().filter_map(together).collect())
    }

    /// Where the images `pictures` go. Together they have no more pixels than one image can have.
    fn areas(&self, regions: &[po::Region], pictures: Vec<Picture>) -> Vec<Area> {
        if pictures.is_empty() {
            return vec![];
        }
        let most_ppi = most_ppi(&pictures);
        let gradients = self.b.gradients();
        let leaves_open = self.o.clips_opaque_images().then(|| self.b.leaves_open(self.elems));
        let area = |p: Picture| {
            let area = self.area(regions, &p, &gradients, leaves_open.as_deref());
            Area { ppi: area.ppi.min(most_ppi), ..area }
        };
        pictures.into_iter().map(area).collect()
    }

    /// Where the image `p` goes. `gradients` are those of each shape ([`Builder::gradients`]), and
    /// `leaves_open` is whether the art of each shape can leave parts of an opaque image open
    /// ([`Builder::leaves_open`]), `None` for an image that is not opaque.
    fn area(&self, regions: &[po::Region], p: &Picture, gradients: &[Vec<ReplacedArt>], leaves_open: Option<&[bool]>) -> Area {
        let (b, o) = (self.b, self.o);
        let held = || p.regions.iter().map(|&k| &regions[k]);
        let gradients_of = |shapes: &mut dyn Iterator<Item = usize>| shapes.flat_map(|i| gradients[i].iter().cloned()).collect::<Vec<_>>();
        let gradient_art = if p.whole {
            let shapes: BTreeSet<usize> = held().flat_map(|r| &r.sources).chain(&p.shapes).copied().collect();
            ClipArea::new(shapes::rectangle(p.rect), FillRule::NonZero).cut(gradients_of(&mut shapes.into_iter()))
        } else {
            let in_region = |r: &po::Region| {
                let art = gradients_of(&mut r.sources.iter().copied());
                if art.is_empty() { art } else { ClipArea::new(r.path.clone(), FillRule::NonZero).cut(art) }
            };
            held().flat_map(in_region).collect()
        };
        // An opaque image covers its clip. The art leaves nothing open where a covering shape paints.
        let gapped = leaves_open.map_or(vec![], |leaves_open| {
            let covers = |i: usize, sources: &[usize]| self.paints[i] && !leaves_open[i] && self.shows(i, sources);
            let open = held().filter(|r| !r.sources.iter().any(|&i| covers(i, &r.sources)));
            open.filter_map(|r| r.path.bounds()).map(shapes::rectangle).collect()
        });
        let mut replaced: Vec<ReplacedArt> = held().filter_map(|r| ReplacedArt::filling(r.path.clone(), FillRule::NonZero)).collect();
        if !p.shapes.is_empty() {
            let mut shown = vec![false; self.leaves.len()];
            p.shapes.iter().for_each(|&i| shown[i] = self.leaves[i]);
            replaced.extend(ClipArea::new(shapes::rectangle(p.rect), FillRule::NonZero).cut(b.replaced(&shown)));
        }
        let clip = (self.clip_art || o.clip_complex_regions)
            .then(|| PathData::new(held().flat_map(|r| r.path.subpaths.iter().cloned()).collect()))
            .filter(|clip| !clip.is_empty());
        Area {
            clip,
            whole: p.whole,
            gradients: gradient_art,
            gapped,
            replaced,
            // Type runs around an image that part of a wrap object lies in, as it does around such a region.
            wraps: held().any(|r| b.region_wraps(&r.sources)),
            ..Area::of(p.rect, p.ppi(o))
        }
    }

    /// Whether the clipping paths around shape `i` show it in the region that `sources` cover (ascending).
    fn shows(&self, i: usize, sources: &[usize]) -> bool {
        !(clips_count() && self.b.hidden(i, sources))
    }

    /// How the group divides, and which of its shapes reach each other. `None` at a balance of 0, when
    /// nothing in it could stay apart, when a box is not finite and when it takes too much work to tell.
    fn division(&self, type_block: bool) -> Result<Option<(Division, Contact)>, Cancelled> {
        let (b, boxes) = (self.b, self.b.shown_boxes());
        if self.o.balance <= 0.0 || boxes.iter().flatten().any(|r| !finite(r)) {
            return Ok(None);
        }
        let count = boxes.len();
        let opaque = if type_block { vec![false; count] } else { b.solids(self.elems) };
        let mut solids = Vec::with_capacity(count);
        for (i, opaque) in opaque.into_iter().enumerate() {
            if i.is_multiple_of(1 << 10) {
                cancel::check()?;
            }
            solids.push(if opaque && boxes[i].is_some() { self.solid(i) } else { None });
        }
        let divides = |i: usize| {
            let replaced = !self.kept[i] && solids[i].is_none() && (self.leaves[i] || self.erasing[i]);
            let covers = b.clip_fill[i] && i >= b.staying_shapes && self.leaves[i];
            boxes[i].is_some() && (replaced || covers)
        };
        let dividers: Vec<usize> = (0..count).filter(|&i| divides(i)).collect();
        let (own, fills): (Vec<usize>, Vec<usize>) = dividers.iter().copied().partition(|&i| !self.kept[i]);
        let mut areas: Vec<Vec<usize>> = overlapping(&own.iter().map(|&i| boxes[i]).collect::<Vec<_>>())?;
        areas.iter_mut().flatten().for_each(|at| *at = own[*at]);
        let replaced = areas.len();
        areas.extend(fills.into_iter().map(|i| vec![i]));
        let solid = (0..count).any(|i| solids[i].is_some() && !self.kept[i]);
        if !solid && replaced < 2 {
            return Ok(None);
        }
        let mut area = vec![None; count];
        for (a, dividers) in areas.iter().enumerate() {
            dividers.iter().for_each(|&i| area[i] = Some(a));
        }
        let mut clips = vec![false; count];
        b.clip_of.iter().flatten().for_each(|&c| clips[c] = true);
        let shown = (0..count).filter(|&i| boxes[i].is_some() && (self.leaves[i] || self.erasing[i])).count();
        let many = shown > self.o.region_limit().unwrap_or(MANY_SHAPES);
        let d = Division { boxes, solids, dividers, area, areas, replaced, clips, solid, wraps: b.wraps.contains(&true), many };
        let contact = self.contact(&d, &vec![false; d.areas.len()])?;
        Ok(contact.map(|contact| (d, contact)))
    }

    /// The paint of opaque shape `shape` alone. `None` when it needs an image.
    fn solid(&self, shape: usize) -> Option<Solid> {
        let mut sources: Vec<usize> = std::iter::successors(Some(shape), |&i| self.b.clip_of[i]).collect();
        sources.reverse();
        let (fill, mixed) = match self.filled(&sources, &self.b.shapes[shape].path) {
            Filled::Paint(fill) => (fill, false),
            Filled::Mixed(fill) => (fill, true),
            Filled::Nothing | Filled::Complex => return None,
        };
        let changes = mixed || changes_look(self.b, self.elems, &sources, &fill.paint);
        Some(Solid { fill: RegionFill { changes, ..fill }, mixed })
    }

    /// Which dividers of `d` reach which of its shapes. Those of the areas that are `boxed` count with
    /// their whole boxes. `None` when that takes more than [`Self::work`].
    fn contact(&self, d: &Division, boxed: &[bool]) -> Result<Option<Contact>, Cancelled> {
        let blocks = Blocks::new(&d.dividers.iter().map(|&i| d.boxes[i]).collect::<Vec<_>>());
        let outlined: Vec<bool> = d.dividers.iter().map(|&i| !is_box(&self.b.shapes[i].path)).collect();
        let mut outlines: HashMap<usize, Option<ClipReach>> = HashMap::new();
        let (mut lines, mut work) = (CONTACT_LINES, self.work);
        let mut misses = |at: usize, r: Rect| {
            let outline = || ClipReach::new(&self.b.shapes[d.dividers[at]].path, &mut lines);
            outlined[at] && outlines.entry(at).or_insert_with(outline).as_ref().is_some_and(|outline| outline.misses(r, &mut work))
        };
        let mut found = Contact { over: vec![false; d.boxes.len()], boxed: HashMap::new(), reached: vec![0; d.areas.len()], lone: false };
        let (mut near, mut looks) = (vec![], 0);
        let painting = d.boxes.iter().enumerate().filter(|(i, _)| self.paints[*i] && d.area[*i].is_none());
        for (i, r) in painting.filter_map(|(i, r)| Some((i, (*r)?))) {
            blocks.touching(&r, &mut near, &mut looks)?;
            if looks > self.work {
                return Ok(None);
            }
            let mut lone = true;
            for &at in &near {
                let divider = d.dividers[at];
                let Some(area) = d.area[divider].filter(|&area| boxed[area] || !misses(at, r)) else { continue };
                lone = false;
                if divider < i {
                    continue;
                }
                found.reached[area] += 1;
                if boxed[area] {
                    found.boxed.entry(i).or_default().push(divider);
                } else {
                    found.over[i] = true;
                }
            }
            found.lone |= lone && d.solids[i].is_some() && !self.kept[i];
        }
        if d.wraps {
            self.reach_wraps(d, &mut found)?;
        }
        Ok(Some(found))
    }

    /// Counts the shapes that touch a divider or a part of a wrap object, directly or through other
    /// shapes, as reached from above. The regions of wrap objects are apart from the others in the output,
    /// so only art that touches neither keeps its place among them.
    fn reach_wraps(&self, d: &Division, found: &mut Contact) -> Result<(), Cancelled> {
        let counts = |i: usize| d.area[i].is_some() || (self.paints[i] && !self.kept[i]);
        let boxes: Vec<Option<Rect>> = d.boxes.iter().enumerate().map(|(i, r)| r.filter(|_| counts(i))).collect();
        found.lone = false;
        for together in overlapping(&boxes)? {
            let apart = !together.iter().any(|&i| d.area[i].is_some() || self.b.wraps[i]);
            for i in together {
                found.over[i] |= !apart;
                found.lone |= apart && d.solids[i].is_some() && !self.kept[i];
            }
        }
        Ok(())
    }

    /// The group divided by `d`, with the `contact` of its shapes. The solid shapes that no divider over
    /// them reaches stay whole, but for those that meet along a clipping path ([`Self::cut_together`]),
    /// and the other shapes make regions.
    ///
    /// Areas that take too many regions, or whose regions can't be made, become an image each, of the
    /// boxes of their dividers. The areas that reach the most shapes do first. When all of them as images
    /// are not enough, the shapes that meet along a clipping path stay whole too, and the areas are tried
    /// again from the start. `None` when that is not enough either.
    fn divided(&self, d: &Division, contact: &Contact) -> Result<Option<FlatGroup>, Cancelled> {
        // A clipped image needs its regions, and the fill of a clipping path that stays can't be cut.
        let can_box = !self.clip_art && !self.o.clip_complex_regions && !d.wraps && d.replaced == d.areas.len();
        let mut largest: Vec<usize> = (0..d.replaced).collect();
        largest.sort_by_key(|&area| Reverse(contact.reached[area] + d.areas[area].len()));
        let most = self.o.region_limit().filter(|_| !every_region());
        let most = most.map(|limit| limit.saturating_mul(d.areas.len()).clamp(DIVIDED_REGIONS.0, DIVIDED_REGIONS.1));
        let mut boxed = vec![false; d.areas.len()];
        let mut edges = self.cut_together(d)?;
        let mut count = 0;
        loop {
            cancel::check()?;
            let found = if count > 0 { self.contact(d, &boxed)? } else { None };
            if count > 0 && found.is_none() {
                return Ok(None);
            }
            let known = WholeOutlines::default();
            let Some(cut) = self.cut(d, found.as_ref().unwrap_or(contact), &boxed, &edges, known) else { return Ok(None) };
            if let Some(regions) = self.regions(&cut, most) {
                return self.in_parts(d, (cut, &boxed), &regions).map(Some);
            }
            // Areas become images first, and then the shapes that meet along a clipping path stay whole.
            if can_box && count < largest.len() {
                count = (count * 8).clamp(1, largest.len());
                largest[..count].iter().for_each(|&area| boxed[area] = true);
            } else if std::mem::take(&mut edges).is_empty() {
                return Ok(None);
            } else {
                boxed.fill(false);
                count = 0;
            }
        }
    }

    /// The shapes of `d` that a clipping path cuts together with another one that they touch. If each of
    /// them were painted up to that path as a whole, its soft edge would show once for each.
    fn cut_together(&self, d: &Division) -> Result<HashSet<usize>, Cancelled> {
        let mut known = WholeOutlines::default();
        let mut cut: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, shape) in self.b.shapes.iter().enumerate() {
            if i.is_multiple_of(1 << 10) {
                cancel::check()?;
            }
            let shows = d.boxes[i].is_some() && self.paints[i] && !self.kept[i];
            let Some(bounds) = shape.path.bounds().filter(|_| shows) else { continue };
            for clip in std::iter::successors(self.b.clip_of[i], |&c| self.b.clip_of[c]) {
                if !known.shows_all(clip, &self.b.shapes[clip], bounds) {
                    cut.entry(clip).or_default().push(i);
                }
            }
        }
        let mut found = HashSet::new();
        for shapes in cut.into_values().filter(|shapes| shapes.len() > 1) {
            let boxes: Vec<Option<Rect>> = shapes.iter().map(|&i| d.boxes[i]).collect();
            let touching = overlapping(&boxes)?.into_iter().filter(|together| together.len() > 1);
            found.extend(touching.flatten().map(|at| shapes[at]));
        }
        Ok(found)
    }

    /// Which shapes of `d` stay whole and which are in the arrangement, without the areas that are
    /// `boxed`. Those of `edges` do not stay whole. `None` when the boxes of these areas can't be cut out
    /// of a shape under them.
    fn cut(&self, d: &Division, contact: &Contact, boxed: &[bool], edges: &HashSet<usize>, mut known: WholeOutlines) -> Option<Cut> {
        let count = d.boxes.len();
        let mut cut = Cut { whole: vec![None; count], parts: BTreeSet::new(), arranged: vec![false; count], outlines: HashMap::new() };
        for i in (0..count).filter(|&i| d.boxes[i].is_some()) {
            // Only shapes that paint are reached or in `edges`.
            let over = contact.over[i] || edges.contains(&i);
            if let Some(area) = d.area[i] {
                cut.arranged[i] = !boxed[area];
            } else if self.kept[i] || !self.paints[i] {
                cut.arranged[i] = over;
            } else if let Some(dividers) = contact.boxed.get(&i) {
                cut.parts.insert(i);
                let own = self.b.whole_outline(i, &mut known)?;
                let boxes = dividers.iter().filter_map(|&i| d.boxes[i]).flat_map(|r| shapes::rectangle(r).subpaths);
                let boxes = PathData::new(boxes.collect());
                known.spend(own.anchor_count() + boxes.anchor_count())?;
                let op = po::BoolOp::Difference;
                let rest = po::try_boolean(&own, FillRule::NonZero, &boxes, FillRule::NonZero, op, po::DEFAULT_PRECISION).ok()?;
                if rest.is_empty() {
                    continue;
                }
                cut.arranged[i] = over;
                if over {
                    cut.outlines.insert(i, rest);
                } else {
                    cut.whole[i] = Some(rest);
                }
            } else if over {
                cut.arranged[i] = true;
            } else {
                // One whose outline can't be made on its own makes regions.
                cut.whole[i] = self.b.whole_outline(i, &mut known);
                cut.arranged[i] = cut.whole[i].is_none();
            }
        }
        Some(cut)
    }

    /// The regions of the arranged shapes of `cut` and the clipping paths around them. `None` when there
    /// are more than `most` and when they can't be made.
    fn regions(&self, cut: &Cut, most: Option<usize>) -> Option<Vec<po::Region>> {
        let mut takes = cut.arranged.clone();
        for i in (0..takes.len()).filter(|&i| cut.arranged[i]) {
            std::iter::successors(self.b.clip_of[i], |&c| self.b.clip_of[c]).for_each(|c| takes[c] = true);
        }
        let order: Vec<usize> = (0..takes.len()).filter(|&i| takes[i]).collect();
        if order.is_empty() {
            return Some(vec![]);
        }
        let shape = |&i: &usize| match cut.outlines.get(&i) {
            Some(path) => po::Shape::new(path.clone(), FillRule::NonZero, i as u64),
            None => self.b.shapes[i].clone(),
        };
        let shapes: Vec<po::Shape> = order.iter().map(shape).collect();
        let mut regions = match most {
            Some(most) => po::regions_within(&shapes, most)?,
            None => po::regions(&shapes),
        };
        regions.iter_mut().flat_map(|r| &mut r.sources).for_each(|source| *source = order[*source]);
        (!regions.is_empty()).then_some(regions)
    }

    /// The group divided by `d` into the whole shapes of `cut`, `regions`, and an image of each of the
    /// areas that are `boxed`.
    fn in_parts(&self, d: &Division, (cut, boxed): (Cut, &[bool]), regions: &[po::Region]) -> Result<FlatGroup, Cancelled> {
        let mut sorted = self.sorted_parts(d, regions);
        let is_whole: Vec<bool> = cut.whole.iter().enumerate().map(|(i, path)| path.is_some() && !cut.parts.contains(&i)).collect();
        for ((i, path), solid) in cut.whole.into_iter().enumerate().zip(&d.solids) {
            let (Some(path), Some(Solid { fill, mixed })) = (path, solid) else { continue };
            let fill = RegionFill { whole: true, ..fill.clone() };
            sorted.painted.push(Painted { bounds: path.bounds(), path, fill, mixed: *mixed, place: i + 1, region: None });
        }
        let in_one = |(_, boxed): &(&Vec<usize>, &bool)| **boxed;
        let picture = |(dividers, _): (&Vec<usize>, &bool)| self.boxed(d, dividers, &cut.parts);
        let pictures: Vec<Picture> = d.areas.iter().zip(boxed).filter(in_one).filter_map(picture).collect();
        if !pictures.is_empty() {
            let erasing: Vec<bool> = (0..self.erasing.len()).map(|i| self.erasing[i] && d.area[i].is_some_and(|area| boxed[area])).collect();
            sorted.erased.extend(self.b.erased_areas(self.elems, &erasing, None));
        }
        let shows = |i: usize| d.boxes[i].is_some() && (self.leaves[i] || self.erasing[i]);
        let whole = |shapes: &Range<usize>| shapes.clone().any(|i| is_whole[i]) && shapes.clone().all(|i| is_whole[i] || !shows(i));
        let whole = self.b.node_shapes.iter().flatten().filter(|(_, shapes)| whole(shapes)).map(|(node, _)| *node).collect();
        Ok(FlatGroup { whole, ..self.finished(regions, sorted, pictures)? })
    }

    /// The image of the boxes of `dividers`, those of an area of `d`. `parts` are the shapes that such
    /// boxes cut.
    fn boxed(&self, d: &Division, dividers: &[usize], parts: &BTreeSet<usize>) -> Option<Picture> {
        let rect = dividers.iter().filter_map(|&i| d.boxes[i]).reduce(|a, b| a.union(b))?;
        let rect = self.stays.others.map_or(rect, |others| rect.intersect(others));
        if rect.area() <= 0.0 {
            return None;
        }
        let under = parts.iter().filter(|&&i| d.boxes[i].is_some_and(|b| b.intersect(rect).area() > 0.0));
        let shapes = dividers.iter().chain(under).copied().collect();
        Some(Picture { rect, regions: vec![], shapes, whole: true, line_art: true, grown: true })
    }

    /// What the `regions` of the art that `d` arranges become. One with a solid shape on top has the paint
    /// of that shape. The regions of each area count together for the raster/vector balance.
    fn sorted_parts(&self, d: &Division, regions: &[po::Region]) -> Sorted {
        let mut sorted = Sorted::default();
        let (mut open, mut counts) = (vec![], vec![0; d.areas.len()]);
        for (k, r) in self.replaced(regions) {
            let top = if self.leaves_some(r) { self.top(d, &r.sources) } else { Top::Nothing };
            match top {
                Top::Nothing => self.erase(&mut sorted, r),
                Top::Solid(i) => {
                    let Some(Solid { fill, mixed }) = &d.solids[i] else { continue };
                    let fill = RegionFill { wraps: self.b.region_wraps(&r.sources), ..fill.clone() };
                    let (path, bounds) = (r.path.clone(), r.path.bounds());
                    sorted.painted.push(Painted { path, bounds, fill, mixed: *mixed, place: i + 1, region: None });
                }
                Top::Divider { area, from } => {
                    counts[area] += 1;
                    open.push((k, area, from));
                }
            }
        }
        let mut over: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (k, area, from) in open {
            let r = &regions[k];
            if self.o.rasterize_all(counts[area]) {
                self.erase(&mut sorted, r);
                over.entry(area).or_default().push(k);
                continue;
            }
            // The art under the solid shape does not show.
            let sources: Vec<usize> = r.sources.iter().copied().filter(|&i| i >= from || d.clips[i]).collect();
            // It comes where the last shape that paints or erases there does. A clipping path does neither.
            let shows = |i: usize| (self.paints[i] || self.erasing[i]) && self.shows(i, &r.sources);
            let top = r.sources.iter().rev().find(|&&i| shows(i)).map_or(0, |i| i + 1);
            self.sort(&mut sorted, (k, r), self.filled(&sources, &r.path), top);
        }
        sorted.over = over.into_values().collect();
        sorted
    }

    /// What shows on top where `sources` lie, shapes that `d` arranges (ascending).
    fn top(&self, d: &Division, sources: &[usize]) -> Top {
        let shown: Vec<usize> = sources.iter().copied().filter(|&i| self.shows(i, sources)).collect();
        let solid = shown.iter().rposition(|&i| d.solids[i].is_some());
        let over = shown.get(solid.map_or(0, |at| at + 1)..).unwrap_or_default();
        let dividers = || over.iter().filter_map(|&i| Some((i, d.area[i]?)));
        // The fill of a clipping path that stays spans all the art inside it.
        match dividers().find(|(i, _)| !self.kept[*i]).or_else(|| dividers().next()) {
            Some((_, area)) => Top::Divider { area, from: solid.map_or(0, |at| shown[at]) },
            None => solid.map_or(Top::Nothing, |at| Top::Solid(shown[at])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// More images than a group can have are joined with those in the same part of it: 10 by 10 of them
    /// become 2 by 2.
    #[test]
    fn images_past_the_limit_are_joined_by_their_place() {
        let picture = |i: u32| {
            let (x, y) = (f64::from(i % 10) * 10.0, f64::from(i / 10) * 10.0);
            let rect = Rect::new(x, y, x + 1.0, y + 1.0);
            Picture { rect, regions: vec![i as usize], shapes: vec![], whole: i == 0, line_art: i == 0, grown: false }
        };
        let joined = by_cell((0..100).map(picture).collect(), 4);
        let rects: Vec<Rect> = joined.iter().map(|p| p.rect).collect();
        let quarters = [(0.0, 0.0), (50.0, 0.0), (0.0, 50.0), (50.0, 50.0)];
        assert_eq!(rects, quarters.map(|(x, y)| Rect::new(x, y, x + 41.0, y + 41.0)));
        assert_eq!(joined.iter().map(|p| p.regions.len()).collect::<Vec<_>>(), [25; 4]);
        // The image of an area over the balance stays one.
        assert_eq!(joined.iter().map(|p| p.whole).collect::<Vec<_>>(), [true, false, false, false]);
    }

    /// Joining a diagonal chain of clipped images lowers the resolution of its neighbor enough
    /// that the padding of the resulting images would overlap.
    #[test]
    fn clipped_images_are_joined_again_at_the_new_resolution() {
        let picture = |rect| Picture { rect, regions: vec![], shapes: vec![], whole: false, line_art: false, grown: false };
        let mut chain: Vec<_> = (0..20)
            .map(|i| {
                let at = 1000.0 * f64::from(i);
                picture(Rect::new(at, at, at + 1000.0, at + 1000.0))
            })
            .collect();
        let neighbor = Rect::new(20_006.0, 19_000.0, 21_006.0, 20_000.0);
        chain.push(picture(neighbor));
        let b = Builder::default();
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        let o = FlattenOptions { line_art_ppi: 72.0, gradient_ppi: 72.0, clip_complex_regions: true, ..Default::default() };
        let group = Group::new(&b, &[], (&stays, false), &o, CONTACT_WORK);
        let pictures = group.pictures(&[], &mut Sorted::default(), chain).unwrap();

        assert_eq!(pictures.len(), 1);
        assert!(pictures[0].rect.contains_rect(neighbor));
    }

    /// Growing a picture down a chain leaves the rest in vector regions when its allowance runs out.
    #[test]
    fn picture_growth_leaves_regions_when_the_work_runs_out() {
        use crate::{Color, Paint};

        let initial = Rect::new(0.0, 0.0, 10.0, 10.0);
        let fill = RegionFill {
            paint: Paint::solid(Color::BLACK),
            alpha: 1.0,
            overprint: false,
            line: 0,
            wraps: false,
            changes: false,
            whole: false,
            mesh_inks: None,
        };
        let chain = [8.0, 16.0, 24.0].map(|x| Rect::new(x, 0.0, x + 10.0, 10.0));
        let anchors = shapes::rectangle(chain[0]).anchor_count();
        for (taken, mut work) in [(1, chain.len() + anchors), (2, chain.len() + 2 + 2 * anchors)] {
            let mut p = Picture { rect: initial, regions: vec![], shapes: vec![], whole: false, line_art: false, grown: true };
            let mut painted: Vec<_> = chain
                .iter()
                .enumerate()
                .map(|(i, &bounds)| Painted {
                    path: shapes::rectangle(bounds),
                    bounds: Some(bounds),
                    fill: fill.clone(),
                    mixed: false,
                    place: i,
                    region: Some(i),
                })
                .collect();

            p.take_in(&mut painted, &mut work).unwrap();

            assert_eq!(p.rect, initial.union(chain[taken - 1]));
            assert_eq!(p.regions, (0..taken).collect::<Vec<_>>());
            let rest: Vec<_> = painted.iter().map(|p| p.bounds.unwrap()).collect();
            assert_eq!(rest, chain[taken..]);
        }
    }

    /// An untouched ring is divided into regions when an earlier ring uses the allowance for its outline.
    #[test]
    fn an_opaque_shape_with_no_outline_budget_makes_regions() {
        use crate::{Appearance, Color, NodeId, NodeKind, Paint};

        let bounds = [0.0, 100.0].map(|x| Rect::new(x, 0.0, x + 40.0, 40.0));
        let rings = [0, 1].map(|i| {
            let r = bounds[i];
            let mut path = shapes::rectangle(r);
            path.subpaths.extend(shapes::rectangle(r.inflate(-10.0, -10.0)).subpaths);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut n = Node::path(NodeId(i as u64 + 1), path, look);
            let NodeKind::Path { rule, .. } = &mut n.kind else { panic!("expected a path") };
            *rule = FillRule::EvenOdd;
            n
        });
        let mut b = Builder::default();
        let elems: Vec<_> = rings.iter().map(|n| b.elem(n).unwrap()).collect();
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        let o = FlattenOptions::default();
        let group = Group::new(&b, &elems, (&stays, false), &o, CONTACT_WORK);
        let (division, contact) = group.division(false).unwrap().unwrap();
        let anchors = b.shapes[0].path.anchor_count();
        for (allowance, second_whole) in [(anchors, false), (2 * anchors, true)] {
            let known = WholeOutlines::with_anchors(allowance);
            let cut = group.cut(&division, &contact, &[], &HashSet::new(), known).unwrap();
            let regions = group.regions(&cut, None).unwrap();
            let flat = group.in_parts(&division, (cut, &[]), &regions).unwrap();

            assert_eq!((flat.regions.len(), flat.areas.len()), (2, 0));
            let rows: Vec<_> = flat.regions.iter().map(|(path, fill)| (path.bounds().unwrap().round(), fill.whole)).collect();
            assert_eq!(rows, [(bounds[0], true), (bounds[1], second_whole)]);
        }
    }

    /// The images of a group together have at most the pixels of one image, with what each one grows by:
    /// two large ones, and many small ones.
    #[test]
    fn the_images_of_a_group_share_its_pixels() {
        for (count, width, height) in [(2_u8, 4_000.0, 8_000.0), (200, 10.0, 20.0)] {
            let rect = Rect::new(0.0, 0.0, width, height);
            let picture = |_| Picture { rect, regions: vec![], shapes: vec![], whole: true, line_art: true, grown: false };
            let scale = most_ppi(&(0..count).map(picture).collect::<Vec<_>>()) / 72.0;
            let side = |points: f64| ((points + 2.0 * REACH) * scale).ceil() + 3.0;
            let pixels = f64::from(count) * side(width) * side(height);
            assert!(pixels <= MAX_PIXELS && pixels > 0.98 * MAX_PIXELS, "{count} images: {pixels} pixels");
        }
    }
}
