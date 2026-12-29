//! Artwork laid on a surface of a photo.
//!
//! A mockup is a group of two: the photo, an image, and above it a mesh envelope around the
//! artwork. The group's extras hold a [`MockupSpec`], from which the envelope's mesh is made: the
//! four corners of the surface on the photo, how the surface bends between them, the relief that
//! the artwork follows, and where on the surface the artwork lies. Corners and relief are shares of
//! the photo's width and height, so the artwork stays on its surface when the photo is moved,
//! turned, scaled or distorted. A crop changes what the shares refer to, so
//! [`MockupSpec::cropped`] works them out again.

use craft_geom::kurbo::Shape as _;
use craft_geom::{Affine, Point, Rect, Vec2};
use craft_texture::relief::{MAX_GRID_SIDE, SurfaceOffsets};
use serde::{Deserialize, Serialize};

use crate::live::{EnvelopeKind, GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, envelope_grid, smooth_handles};
use crate::{CanvasKind, Node, NodeKind};

/// How far past the photo's edges a corner of the surface may lie, as a share of the photo.
pub const CORNER_REACH: f64 = 1.0;

/// The longer side of the grid of relief that a mockup keeps.
pub const RELIEF_GRID: usize = 64;

/// How far an offset of 1 moves the artwork at full strength, as a share of the photo's shorter side.
const RELIEF_SHARE: f64 = 0.17;

/// The least width and height of artwork, as a share of its surface.
const MIN_SIZE: f64 = 1e-3;

/// The greatest distance and size a [`Placement`] takes, in widths and heights of the surface.
const MAX_REACH: f64 = 100.0;

/// Where artwork lies on its surface. The surface runs from 0 to 1 on both axes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// The artwork's center, across the surface from its left edge.
    pub x: f64,
    /// The artwork's center, down the surface from its upper edge.
    pub y: f64,
    /// The artwork's width before it is turned, as a share of the surface's.
    pub width: f64,
    /// The artwork's height before it is turned, as a share of the surface's.
    pub height: f64,
    /// Degrees clockwise about the center.
    #[serde(default)]
    pub rotation: f64,
}

impl Placement {
    /// Artwork that covers the surface from corner to corner.
    pub const FULL: Self = Self { x: 0.5, y: 0.5, width: 1.0, height: 1.0, rotation: 0.0 };

    fn check(&self) -> Result<(), &'static str> {
        let size = MIN_SIZE..=MAX_REACH;
        let near = |v: f64| v.is_finite() && v.abs() <= MAX_REACH;
        if !near(self.x) || !near(self.y) || !size.contains(&self.width) || !size.contains(&self.height) || !self.rotation.is_finite() {
            return Err("the artwork's position and rotation must be numbers, and its width and height at least 0.1% of the surface");
        }
        Ok(())
    }

    /// This placement for artwork of the proportions `art` (width over height) on a surface of
    /// `surface` (width over height). The greater of the width and the height, as shares of the
    /// surface, stays the greater one's share, so artwork no larger than the surface stays so. If
    /// the placement already fits the first artwork's proportions, returning to those proportions
    /// restores its first size. Artwork that is too long and thin for a mockup keeps its
    /// proportions, and [`MockupSpec::check`] refuses it. Returns the placement unchanged if either
    /// `art` or `surface` is zero, negative, or non-finite.
    #[must_use]
    pub fn fitting(self, art: f64, surface: f64) -> Self {
        if [art, surface].iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return self;
        }
        let share = self.width.max(self.height);
        // The width over the height, both as shares of the surface.
        let shape = art / surface;
        Self { width: share * shape.min(1.0), height: share / shape.max(1.0), ..self }
    }
}

/// The relief of the photographed surface, which the artwork follows.
#[derive(Clone, Debug, PartialEq)]
pub struct Relief {
    /// How far the artwork moves, on a grid over the Mockup's photo as it was when the relief was
    /// read. After a crop, `uncropped` maps the cropped photo to that grid.
    pub offsets: SurfaceOffsets,
    /// How far the artwork follows it, 0 to 100.
    pub strength: f64,
    /// The photo it was read from, when the mockup's photo is now a crop of that one.
    pub uncropped: Option<Uncropped>,
}

/// The photo that a [`Relief`] was read from, seen from the crop of it that the mockup shows now.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Uncropped {
    /// Maps shares of the crop's width and height to shares of the whole photo's.
    pub map: Affine,
    /// The whole photo's width over its height, in pixels.
    pub aspect: f64,
}

impl Uncropped {
    fn check(&self) -> Result<(), &'static str> {
        let turns = self.map.determinant();
        if self.map.is_finite() && turns.is_finite() && turns != 0.0 && self.aspect.is_finite() && self.aspect > 0.0 {
            return Ok(());
        }
        Err("the relief's place on the photo must be made of numbers and have an area")
    }
}

/// A [`Relief`] on the mockup's photo, in shares of the photo's width and height.
struct Shift<'a> {
    offsets: &'a SurfaceOffsets,
    /// How far an offset of 1 moves the artwork, as shares of the width and height of the photo the
    /// offsets were read from.
    scale: [f64; 2],
    /// From the mockup's photo to that one, and back.
    map: Affine,
    back: Affine,
}

impl Shift<'_> {
    /// Where the flat artwork's point `p` lands.
    fn place(&self, p: Point) -> Option<Point> {
        let p = self.map * p;
        let [x, y] = self.offsets.place(p.x, p.y, self.scale)?;
        Some(self.back * Point::new(x, y))
    }

    /// The flat artwork's point that lands at `p`: the reverse of [`Self::place`].
    fn lift(&self, p: Point) -> Point {
        let p = self.map * p;
        let [x, y] = self.offsets.sample(p.x, p.y);
        self.back * (p + Vec2::new(x * self.scale[0], y * self.scale[1]))
    }
}

#[derive(Serialize, Deserialize)]
struct ReliefWire {
    columns: usize,
    rows: usize,
    /// The x and y offset of each sample, row by row.
    offsets: Vec<f32>,
    strength: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uncropped: Option<Uncropped>,
}

impl Serialize for Relief {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let offsets = self.offsets.offsets().iter().flatten().copied().collect();
        let (columns, rows) = (self.offsets.width(), self.offsets.height());
        ReliefWire { columns, rows, offsets, strength: self.strength, uncropped: self.uncropped }.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Relief {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let wire = ReliefWire::deserialize(d)?;
        let (pairs, rest) = wire.offsets.as_chunks::<2>();
        if !rest.is_empty() {
            return Err(D::Error::custom("a mockup's relief needs an x and a y offset for each sample"));
        }
        let offsets = SurfaceOffsets::new(wire.columns, wire.rows, pairs.to_vec()).map_err(D::Error::custom)?;
        Ok(Self { offsets, strength: wire.strength, uncropped: wire.uncropped })
    }
}

/// The surface of a mockup and the artwork's place on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MockupSpec {
    /// The surface's corners on the photo, as shares of its width and height: top left, top right,
    /// bottom right, bottom left.
    pub corners: [Point; 4],
    /// The width over the height that the surface had on the page when its corners were set. The
    /// artwork is turned in these proportions, so a photo stretched later stretches it too.
    pub aspect: f64,
    /// How far the middle of the surface bows out of its corners, from -1 to 1: down the surface,
    /// as a label around an upright bottle does, and across it. 1 is half the surface's size.
    #[serde(default)]
    pub bend: [f64; 2],
    /// The folds or the depth that the artwork follows. `None` for a smooth surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relief: Option<Relief>,
    /// Where the artwork lies on the surface.
    pub placement: Placement,
}

/// The most values that a surface in a file holds: the offsets of the largest grid of relief there
/// is, and room for the settings beside them.
const FILE_VALUES: usize = 2 * MAX_GRID_SIDE * MAX_GRID_SIDE + 100;

std::thread_local! {
    /// How many surfaces the objects read on this thread lost since [`counting_unusable`] began.
    /// `None` outside it.
    static UNUSABLE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Run `read`, which reads objects with serde, and count the mockups among them whose surface could
/// not be used, which it left as plain art. See [`unusable_note`].
pub fn counting_unusable<T>(read: impl FnOnce() -> T) -> (T, usize) {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNUSABLE.set(self.0);
        }
    }
    let _restore = Restore(UNUSABLE.replace(Some(0)));
    let out = read();
    (out, UNUSABLE.get().unwrap_or_default())
}

/// The warning for a file in which [`counting_unusable`] counted `count` mockups. `None` for none.
pub fn unusable_note(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("the settings of a Mockup can't be used; its photo and artwork open as a plain group".into()),
        _ => Some(format!("the settings of {count} Mockups can't be used; their photos and artwork open as plain groups")),
    }
}

fn count_unusable() {
    UNUSABLE.set(UNUSABLE.get().map(|n| n + 1));
}

/// The surface a file holds for a group, and `None` for one that cannot be used, so that the group
/// opens as plain art ([`counting_unusable`] counts it). One of more than [`FILE_VALUES`] values is
/// not kept in memory to look at it.
pub(crate) fn from_file<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Box<MockupSpec>>, D::Error> {
    let value = crate::skip::value_of_at_most(d, FILE_VALUES)?;
    // A null is a group without a surface.
    if value.as_ref().is_some_and(serde_json::Value::is_null) {
        return Ok(None);
    }
    let spec = value.and_then(|v| serde_json::from_value::<MockupSpec>(v).ok()).filter(|m| m.check().is_ok());
    if spec.is_none() {
        count_unusable();
    }
    Ok(spec.map(Box::new))
}

/// Makes a mockup read from a file plain art when its surface gives no mesh on its photo, as one past
/// the vanishing line does. It keeps the artwork as the file draws it, and the photo can be moved.
pub(crate) fn drop_unusable(node: &mut Node) {
    if parts(node).is_some_and(|(image, _, spec)| spec.envelope(image).is_err()) {
        node.extras_mut().mockup = None;
        count_unusable();
    }
}

/// How far a bend of 1 moves the point at `t` along the other axis: nothing at the corners, half
/// the surface in the middle.
fn bow(t: f64) -> f64 {
    2.0 * t * (1.0 - t)
}

/// Said when part of the artwork has no place on the photo.
const VANISHED: &str = "the artwork reaches past the surface's vanishing line; move it back or make it smaller";

/// Said when the mesh would turn over in some place.
const FOLDED: &str = "the artwork folds over itself on this surface; lower the relief strength or the bend, or make the artwork smaller";

impl MockupSpec {
    /// Whether every value is in range and the corners make a convex shape.
    pub fn check(&self) -> Result<(), &'static str> {
        let reach = -CORNER_REACH..=1.0 + CORNER_REACH;
        if self.corners.iter().any(|p| !reach.contains(&p.x) || !reach.contains(&p.y)) {
            return Err("the surface's corners must lie on the photo or near it");
        }
        if crate::image_quad::check(&self.corners).is_err() {
            return Err("the surface's corners must make a convex shape, in order around it");
        }
        if self.bend.iter().any(|b| !(-1.0..=1.0).contains(b)) {
            return Err("the bend must be from -100% to 100%");
        }
        if self.relief.as_ref().is_some_and(|r| !(0.0..=100.0).contains(&r.strength)) {
            return Err("the relief strength must be 0 to 100");
        }
        if let Some(uncropped) = self.relief.as_ref().and_then(|r| r.uncropped) {
            uncropped.check()?;
        }
        if !self.aspect.is_finite() || self.aspect <= 0.0 {
            return Err("the surface's proportions must be a positive number");
        }
        self.placement.check()
    }

    /// This surface with its [`aspect`](Self::aspect) measured along its sides on the page, where
    /// `image`, the mockup's photo, can have other proportions than its pixels. It keeps the one it
    /// has when a corner has no place there.
    #[must_use]
    pub fn measured(self, image: &Node) -> Self {
        let aspect = || {
            let [a, b, c, d] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|uv| self.photo_point(image, uv.into()));
            let (a, b, c, d) = (a?, b?, c?, d?);
            Some((a.distance(b) + d.distance(c)) / (a.distance(d) + b.distance(c)))
        };
        let aspect = aspect().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(self.aspect);
        Self { aspect, ..self }
    }

    /// This surface for `cut`, an image that shows a part of `photo`, the mockup's photo, in place on
    /// the page: the surface and its relief stay where they are there. Neither image is distorted.
    /// `None` when one of them has no area.
    pub fn cropped(&self, photo: &Node, cut: &Node) -> Option<Self> {
        let NodeKind::Image(im) = &photo.kind else { return None };
        let whole_share = |x: f64, y: f64| photo_share(photo, on_page(cut, Point::new(x, y))?);
        let mut spec = self.clone();
        for corner in &mut spec.corners {
            *corner = photo_share(cut, on_page(photo, *corner)?)?;
        }
        if let Some(relief) = &mut spec.relief {
            let (o, x, y) = (whole_share(0.0, 0.0)?, whole_share(1.0, 0.0)?, whole_share(0.0, 1.0)?);
            let map = Affine::new([x.x - o.x, x.y - o.y, y.x - o.x, y.y - o.y, o.x, o.y]);
            relief.uncropped = Some(match relief.uncropped {
                Some(first) => Uncropped { map: first.map * map, ..first },
                None => Uncropped { map, aspect: f64::from(im.width) / f64::from(im.height) },
            });
        }
        Some(spec)
    }

    /// How the relief moves the artwork on a photo of `w` × `h` pixels.
    fn relief_on(&self, w: f64, h: f64) -> Option<Shift<'_>> {
        let relief = self.relief.as_ref()?;
        let (map, (w, h)) = relief.uncropped.map_or((Affine::IDENTITY, (w, h)), |u| (u.map, (u.aspect, 1.0)));
        let reach = RELIEF_SHARE * relief.strength / 100.0 * w.min(h);
        Some(Shift { offsets: &relief.offsets, scale: [reach / w, reach / h], map, back: map.inverse() })
    }

    /// Where the middle of the artwork is drawn, with the surface's relief.
    pub fn center(&self, image: &Node) -> Option<Point> {
        let NodeKind::Image(im) = &image.kind else { return None };
        let p = self.flat(Point::new(self.placement.x, self.placement.y))?;
        match self.relief_on(f64::from(im.width), f64::from(im.height)) {
            Some(relief) => on_page(image, relief.place(p)?),
            None => on_page(image, p),
        }
    }

    /// The point of the surface that [`Self::center`] draws at the document's point `p` when the
    /// middle of the artwork lies on it.
    pub fn center_at(&self, image: &Node, p: Point) -> Option<Point> {
        let NodeKind::Image(im) = &image.kind else { return None };
        let q = photo_share(image, p)?;
        self.flat_reverse(self.relief_on(f64::from(im.width), f64::from(im.height)).map_or(q, |relief| relief.lift(q)))
    }

    /// The point of the photo, as shares of its size, at `uv` of the surface without its relief.
    fn flat(&self, uv: Point) -> Option<Point> {
        let x = uv.x + self.bend[1] * bow(uv.y);
        let y = uv.y + self.bend[0] * bow(x);
        crate::image_quad::square_to(&self.corners).apply(Point::new(x, y))
    }

    /// Where `uv` of the surface, without its relief, is in the document. `image` is the mockup's photo.
    pub fn photo_point(&self, image: &Node, uv: Point) -> Option<Point> {
        on_page(image, self.flat(uv)?)
    }

    /// The reverse of [`Self::flat`].
    fn flat_reverse(&self, p: Point) -> Option<Point> {
        let q = crate::image_quad::square_to(&self.corners).inverse()?.apply(p)?;
        let y = q.y - self.bend[0] * bow(q.x);
        Some(Point::new(q.x - self.bend[1] * bow(y), y))
    }

    /// The mesh that lays the artwork on the surface of `image`, the mockup's photo.
    pub fn envelope(&self, image: &Node) -> Result<EnvelopeKind, &'static str> {
        self.check()?;
        let NodeKind::Image(im) = &image.kind else { return Err("a mockup needs a photo") };
        let map = image.image_map().filter(|_| im.width > 0 && im.height > 0).ok_or("the photo has no pixels")?;
        let (w, h) = (f64::from(im.width), f64::from(im.height));
        let (aspect, place) = (self.aspect, self.placement);
        let turn = craft_geom::rotate_deg(place.rotation);
        let relief = self.relief_on(w, h);
        // A smooth mesh draws between its points, so a bend needs more of them than a flat
        // surface, and relief more again.
        let cells: u32 = match (&relief, self.bend) {
            (Some(_), _) => 32,
            (None, [0.0, 0.0]) => 8,
            (None, _) => 16,
        };
        let at = |s: f64, t: f64| {
            // Turned in the surface's own proportions, so the artwork keeps its angles.
            let arm = turn * Point::new((s - 0.5) * place.width * aspect, (t - 0.5) * place.height);
            let mut p = self.flat(Point::new(place.x + arm.x / aspect, place.y + arm.y)).ok_or(VANISHED)?;
            if let Some(relief) = &relief {
                p = relief.place(p).ok_or(FOLDED)?;
            }
            map.apply(Point::new(p.x * w, p.y * h)).filter(|p| p.is_finite()).ok_or(VANISHED)
        };
        let mut points = Vec::with_capacity((cells as usize + 1).pow(2));
        for row in 0..=cells {
            for col in 0..=cells {
                let (s, t) = (f64::from(col) / f64::from(cells), f64::from(row) / f64::from(cells));
                points.push(at(s, t)?);
            }
        }
        if folds(cells as usize, &points) {
            return Err(FOLDED);
        }
        let handles = short_handles(cells, &points);
        if envelope_grid(cells, cells, &points, &handles).is_none_or(|mesh| patches_fold(&mesh)) {
            return Err(FOLDED);
        }
        Ok(EnvelopeKind::Mesh { rows: cells, cols: cells, points, handles })
    }

    /// Build the envelope and check that its curved outline lies on the canvas.
    pub fn envelope_on_canvas(&self, image: &Node, canvas: CanvasKind) -> Result<EnvelopeKind, &'static str> {
        let mesh = self.envelope(image)?;
        // A mesh without handles of its own still curves past its points, which are all that
        // `envelope_bounds` measures of it.
        let outline = match &mesh {
            EnvelopeKind::Mesh { rows, cols, points, handles } => envelope_grid(*rows, *cols, points, handles).map(|grid| grid.outline()),
            _ => None,
        };
        if outline.is_some_and(|outline| !canvas.contains_rect(outline.to_bezpath().bounding_box())) {
            return Err("the Mockup artwork reaches beyond the canvas");
        }
        Ok(mesh)
    }

    /// The heap bytes the spec holds.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.relief.as_ref().map_or(0, |r| std::mem::size_of_val(r.offsets.offsets()))
    }
}

/// The handles of a grid of `cells` × `cells` whose smooth curves would run past the next point, as
/// they do where one cell is much shorter than the next: those of the smooth mesh, each at most half as
/// long as its side of the cell. Empty, which is the smooth mesh, when no handle is longer. They keep
/// their directions: [`patches_fold`] finds a mesh that they turn over.
fn short_handles(cells: u32, points: &[Point]) -> Vec<[Vec2; 4]> {
    let mut handles = smooth_handles(cells, cells, points);
    let width = cells as usize + 1;
    let mut long = false;
    for (i, handle) in handles.iter_mut().enumerate() {
        let (row, col) = (i / width, i % width);
        let next = [
            (H_RIGHT, (col + 1 < width).then_some(i + 1)),
            (H_LEFT, (col > 0).then(|| i - 1)),
            (H_DOWN, (row + 1 < width).then_some(i + width)),
            (H_UP, (row > 0).then(|| i - width)),
        ];
        for (slot, next) in next {
            let Some(next) = next else { continue };
            let (length, most) = (handle[slot].hypot(), points[i].distance(points[next]) / 2.0);
            if length > most {
                handle[slot] *= most / length;
                long = true;
            }
        }
    }
    if long { handles } else { vec![] }
}

/// The document's point at `share` of the width and height of the photo `image`: the reverse of
/// [`photo_share`].
fn on_page(image: &Node, share: Point) -> Option<Point> {
    let NodeKind::Image(im) = &image.kind else { return None };
    image.image_map()?.apply(Point::new(share.x * f64::from(im.width), share.y * f64::from(im.height)))
}

/// The document's point `p` as a share of the width and height of the photo `image`.
pub fn photo_share(image: &Node, p: Point) -> Option<Point> {
    let NodeKind::Image(im) = &image.kind else { return None };
    if im.width == 0 || im.height == 0 {
        return None;
    }
    let p = image.image_map()?.inverse()?.apply(p)?;
    Some(Point::new(p.x / f64::from(im.width), p.y / f64::from(im.height)))
}

/// The corners of the box `art` of the document as a mockup's surface on `image`, when all of them
/// are on the photo.
pub fn corners_under(image: &Node, art: Rect) -> Option<[Point; 4]> {
    let on_photo = |x: f64, y: f64| photo_share(image, Point::new(x, y)).filter(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y));
    let corners = [on_photo(art.x0, art.y0)?, on_photo(art.x1, art.y0)?, on_photo(art.x1, art.y1)?, on_photo(art.x0, art.y1)?];
    crate::image_quad::check(&corners).is_ok().then_some(corners)
}

/// Whether one of `turns`, areas with a sign for the way round, goes the other way round from the
/// first, or is no area.
fn turns_over(mut turns: impl Iterator<Item = f64>) -> bool {
    let mut first = 0.0;
    turns.any(|turn| {
        if first == 0.0 {
            first = turn.signum();
        }
        turn == 0.0 || !turn.is_finite() || turn.signum() != first
    })
}

/// Whether some cell of a grid of `cells` × `cells` turns the other way round from the first, or
/// has no area.
fn folds(cells: usize, points: &[Point]) -> bool {
    let width = cells + 1;
    let corners = (0..cells).flat_map(|row| (0..cells).map(move |col| row * width + col));
    turns_over(corners.flat_map(|i| {
        let [a, b, c, d] = [i, i + 1, i + width, i + width + 1].map(|i| points[i]);
        [(b - a).cross(c - a), (d - b).cross(c - b)]
    }))
}

/// [`folds`] for the curved patches of `mesh`, which can turn over between points that do not. Each
/// patch is measured at its corners and at places between them.
fn patches_fold(mesh: &GradientMesh) -> bool {
    const PLACES: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
    let places = || PLACES.into_iter().flat_map(|v| PLACES.map(|u| (u, v)));
    let patches = (0..mesh.rows as usize).flat_map(|r| (0..mesh.cols as usize).map(move |c| (r, c)));
    turns_over(patches.flat_map(|(r, c)| places().map(move |(u, v)| mesh.turn_at((r, c), u, v))))
}

/// The photo, the envelope around the artwork and the surface of the mockup `node`. `None` for any
/// other node, and for a mockup whose group was changed into something else.
pub fn parts(node: &Node) -> Option<(&Node, &Node, &MockupSpec)> {
    let NodeKind::Group { clip: false, children } = &node.kind else { return None };
    let [image, envelope] = children.as_slice() else { return None };
    if !matches!(image.kind, NodeKind::Image(_)) || !matches!(envelope.kind, NodeKind::Envelope { .. }) {
        return None;
    }
    Some((image, envelope, node.extras().mockup.as_deref()?))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::live::EnvelopeOptions;
    use crate::{ImageObject, NodeId};

    const CORNERS: [Point; 4] = [Point::new(0.2, 0.2), Point::new(0.8, 0.3), Point::new(0.75, 0.8), Point::new(0.25, 0.9)];

    fn image(width: u32, height: u32, xf: Affine) -> ImageObject {
        ImageObject { key: "photo".into(), width, height, xf, link: None, placement: Default::default(), pixels: None }
    }

    fn node(image: ImageObject) -> Node {
        Node::new(NodeId(1), NodeKind::Image(Box::new(image)))
    }

    fn photo() -> Node {
        node(image(400, 200, Affine::translate((10.0, 20.0))))
    }

    fn spec() -> MockupSpec {
        MockupSpec { corners: CORNERS, aspect: 1.0, bend: [0.0; 2], relief: None, placement: Placement::FULL }.measured(&photo())
    }

    fn mesh(spec: &MockupSpec) -> (usize, Vec<Point>) {
        let EnvelopeKind::Mesh { cols, points, .. } = spec.envelope(&photo()).unwrap() else { panic!("a mesh") };
        (cols as usize + 1, points)
    }

    fn on_page(p: Point) -> Point {
        Point::new(10.0 + p.x * 400.0, 20.0 + p.y * 200.0)
    }

    /// Full artwork ends at the surface's corners, bent or not, and a bend moves the middle of the
    /// top edge down.
    #[test]
    fn full_artwork_meets_the_corners_and_bends_between_them() {
        let bent = MockupSpec { bend: [0.4, 0.2], ..spec() };
        for spec in [spec(), bent.clone()] {
            let (width, points) = mesh(&spec);
            let last = points.len() - 1;
            for (i, corner) in [0, width - 1, last, last + 1 - width].into_iter().zip(CORNERS) {
                assert!(points[i].distance(on_page(corner)) < 1e-6, "{:?} {corner:?}", points[i]);
            }
        }
        let top = |spec: &MockupSpec| {
            let (width, points) = mesh(spec);
            points[width / 2].y
        };
        assert!(top(&bent) > top(&spec()));
    }

    /// Turning artwork a quarter keeps its corners a rectangle's on an upright surface, whatever
    /// the surface's proportions are.
    #[test]
    fn turned_artwork_keeps_its_angles() {
        let corners = [Point::new(0.1, 0.1), Point::new(0.9, 0.1), Point::new(0.9, 0.6), Point::new(0.1, 0.6)];
        let placement = Placement { width: 0.3, height: 0.4, rotation: 30.0, ..Placement::FULL };
        let (width, points) = mesh(&MockupSpec { corners, placement, ..spec() }.measured(&photo()));
        let (a, b, d) = (points[0], points[width - 1], points[points.len() - width]);
        assert!(((b - a).dot(d - a) / ((b - a).hypot() * (d - a).hypot())).abs() < 1e-9);
        assert!(b.y > a.y, "a positive rotation turns clockwise");
    }

    /// The middle of the artwork is the middle point of its mesh, with a bend and relief too, and
    /// the page's point there leads back to it.
    #[test]
    fn the_middle_of_the_artwork_is_found_both_ways() {
        let image = photo();
        let offsets = SurfaceOffsets::new(2, 2, vec![[0.3, -0.1], [0.1, 0.2], [0.2, 0.0], [0.4, 0.3]]).unwrap();
        for relief in [None, Some(Relief { offsets, strength: 60.0, uncropped: None })] {
            for uv in [Point::new(0.1, 0.9), Point::new(0.5, 0.5), Point::new(0.8, 0.2)] {
                let placement = Placement { x: uv.x, y: uv.y, width: 0.1, height: 0.1, rotation: 0.0 };
                let spec = MockupSpec { bend: [0.5, -0.3], relief: relief.clone(), placement, ..spec() };
                let (center, points) = (spec.center(&image).unwrap(), mesh(&spec).1);
                assert!(points[points.len() / 2].distance(center) < 1e-6, "{uv:?}");
                assert!(spec.center_at(&image, center).unwrap().distance(uv) < 1e-6, "{uv:?}");
            }
        }
    }

    /// Stretching the photo stretches turned artwork with it: each point stays on its pixel.
    #[test]
    fn a_stretched_photo_takes_turned_artwork_along() {
        let placement = Placement { width: 0.3, height: 0.4, rotation: 30.0, ..Placement::FULL };
        let spec = MockupSpec { placement, ..spec() };
        let mut image = photo();
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        let stretch = Affine::scale_non_uniform(2.0, 1.0);
        im.xf = stretch * im.xf;
        let EnvelopeKind::Mesh { points, .. } = spec.envelope(&image).unwrap() else { panic!("a mesh") };
        for (after, before) in points.iter().zip(mesh(&spec).1) {
            assert!(after.distance(stretch * before) < 1e-6, "{after:?} {before:?}");
        }
    }

    #[test]
    fn relief_moves_the_artwork_against_its_offsets() {
        let offsets = SurfaceOffsets::new(2, 2, vec![[0.3, 0.0]; 4]).unwrap();
        let with = |strength| MockupSpec { relief: Some(Relief { offsets: offsets.clone(), strength, uncropped: None }), ..spec() };
        let (flat, half, full) = (mesh(&with(0.0)).1, mesh(&with(50.0)).1, mesh(&with(100.0)).1);
        for ((flat, half), full) in flat.iter().zip(&half).zip(&full) {
            assert!(full.x < half.x && half.x < flat.x && (full.y - flat.y).abs() < 1e-9);
        }
    }

    /// The surface and its relief stay in place on a photo that is cut, also out of a turned one, and
    /// on the same picture with other pixels. The relief keeps its offsets and its strength, so the
    /// strongest one can be cut to a small photo too.
    #[test]
    fn a_crop_leaves_the_surface_and_its_relief_in_place() {
        let offsets = SurfaceOffsets::new(1, 1, vec![[0.3, -0.1]]).unwrap();
        let spec = MockupSpec { relief: Some(Relief { offsets: offsets.clone(), strength: 100.0, uncropped: None }), ..spec() };
        let turned = Affine::translate((300.0, 0.0)) * craft_geom::rotate_deg(90.0);
        let at = Affine::translate((10.0, 20.0));
        for (old, new) in [
            (image(400, 200, at), image(200, 100, Affine::translate((110.0, 20.0)))),
            (image(400, 200, turned), image(200, 300, Affine::translate((100.0, 100.0)))),
            // A stretched photo made again with square pixels.
            (image(100, 100, Affine::scale_non_uniform(2.0, 1.0)), image(200, 100, Affine::IDENTITY)),
            (image(400, 200, at), image(800, 400, at * Affine::scale(0.5))),
        ] {
            let (old, new) = (node(old), node(new));
            let cut = spec.cropped(&old, &new).unwrap();
            let relief = cut.relief.as_ref().unwrap();
            assert_eq!((&relief.offsets, relief.strength), (&offsets, 100.0));
            let points = |spec: &MockupSpec, image: &Node| match spec.envelope(image).unwrap() {
                EnvelopeKind::Mesh { points, .. } => points,
                other => panic!("{other:?}"),
            };
            let (before, after) = (points(&spec, &old), points(&cut, &new));
            assert_eq!((before.len(), after.len()), (33 * 33, 33 * 33));
            let moved = before.iter().zip(&after).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
            assert!(moved < 1e-6, "{moved}");
        }
    }

    #[test]
    fn values_out_of_range_are_refused() {
        let place = Placement::FULL;
        let mut crossed = CORNERS;
        crossed.swap(0, 1);
        let far = [Point::new(-5.0, 0.0), CORNERS[1], CORNERS[2], CORNERS[3]];
        let offsets = SurfaceOffsets::new(1, 1, vec![[0.0; 2]]).unwrap();
        let cropped = |map, aspect| Some(Relief { offsets: offsets.clone(), strength: 50.0, uncropped: Some(Uncropped { map, aspect }) });
        for bad in [
            MockupSpec { relief: cropped(Affine::scale(0.0), 1.0), ..spec() },
            MockupSpec { relief: cropped(Affine::translate((f64::NAN, 0.0)), 1.0), ..spec() },
            MockupSpec { relief: cropped(Affine::IDENTITY, 0.0), ..spec() },
            MockupSpec { corners: crossed, ..spec() },
            MockupSpec { corners: far, ..spec() },
            MockupSpec { bend: [f64::NAN, 0.0], ..spec() },
            MockupSpec { bend: [0.0, 1.5], ..spec() },
            MockupSpec { aspect: 0.0, ..spec() },
            MockupSpec { relief: Some(Relief { offsets: offsets.clone(), strength: 101.0, uncropped: None }), ..spec() },
            MockupSpec { placement: Placement { width: 0.0, ..place }, ..spec() },
            MockupSpec { placement: Placement { rotation: f64::INFINITY, ..place }, ..spec() },
        ] {
            assert!(bad.check().is_err() && bad.envelope(&photo()).is_err(), "{bad:?}");
        }
    }

    /// On a surface that narrows to almost a point, the curves between the mesh's points run on
    /// without turning back, though the cells beside each other differ much in length.
    #[test]
    fn a_steep_surface_has_no_curve_that_turns_back() {
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 0.01)];
        let EnvelopeKind::Mesh { cols, points, handles, .. } = (MockupSpec { corners, ..spec() }).envelope(&photo()).unwrap() else {
            panic!("a mesh")
        };
        for i in 0..cols as usize {
            let (side, start, end) = (points[i + 1] - points[i], handles[i][H_RIGHT], -handles[i + 1][H_LEFT]);
            let along = |v: Vec2| v.dot(side) / side.hypot2();
            assert!(along(start) >= 0.0 && along(end) >= 0.0 && along(start) + along(end) <= 1.0 + 1e-9, "{i}: {start:?} {end:?} on {side:?}");
        }
    }

    /// A photo made twice as wide on the page: square artwork stays square there.
    #[test]
    fn proportions_are_those_of_the_page() {
        let mut image = photo();
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        im.xf = Affine::scale_non_uniform(2.0, 1.0);
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 1.0)];
        let spec = MockupSpec { corners, ..spec() }.measured(&image);
        let aspect = spec.aspect;
        assert!((aspect - 4.0).abs() < 1e-9, "{aspect}");
        let (width, points) = {
            let placement = Placement::FULL.fitting(1.0, aspect);
            let EnvelopeKind::Mesh { cols, points, .. } = (MockupSpec { placement, ..spec }).envelope(&image).unwrap() else { panic!("a mesh") };
            (cols as usize + 1, points)
        };
        let (across, down) = (points[0].distance(points[width - 1]), points[0].distance(points[points.len() - width]));
        assert!((across - down).abs() < 1e-6, "{across} × {down}");
    }

    /// The lowest place of a bent edge lies between two points of the mesh, about 0.4 pt below them:
    /// the edge has to fit the canvas there too.
    #[test]
    fn a_curve_past_the_points_of_the_mesh_has_to_fit_the_canvas() {
        let canvas = CanvasKind::default();
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 1.0)];
        let placement = Placement { x: 0.5 + 1.0 / 32.0, ..Placement::FULL };
        let spec = MockupSpec { corners, bend: [1.0, 0.0], placement, ..spec() };
        let mut image = photo();
        let EnvelopeKind::Mesh { points, handles, .. } = spec.envelope(&image).unwrap() else { panic!("a mesh") };
        assert_eq!(handles, Vec::<[Vec2; 4]>::new());
        let lowest = points.iter().map(|p| p.y).fold(f64::MIN, f64::max);
        for (gap, fits) in [(1.0, true), (0.1, false)] {
            let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
            im.xf = Affine::translate((10.0, 20.0 + canvas.coord_limit() - lowest - gap));
            assert_eq!(spec.envelope_on_canvas(&image, canvas).is_ok(), fits, "{gap}");
        }
    }

    /// A mesh with one point pulled past its neighbors folds over.
    #[test]
    fn a_folded_mesh_is_found() {
        let mut points = crate::live::grid_points(Rect::new(0.0, 0.0, 4.0, 4.0), 4, 4);
        assert!(!folds(4, &points));
        points[6].x = 3.5;
        assert!(folds(4, &points));
    }

    /// Points that do not turn over can have curves between them that do.
    #[test]
    fn a_curved_patch_that_folds_is_refused() {
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 1.0)];
        let placement = Placement {
            x: -1.798486422419689,
            y: 2.217470205524144,
            width: 1.1611410524021626,
            height: 0.12853122851049592,
            rotation: 2.4789641486730716,
        };
        let flat = MockupSpec { corners, aspect: 1.0, bend: [0.0; 2], relief: None, placement };
        assert_eq!(mesh(&flat).1.len(), 81);
        let bent = MockupSpec { bend: [-0.9880422336003603, -0.7468409730466028], ..flat };
        assert_eq!(bent.envelope(&photo()).err(), Some(FOLDED));
    }

    /// Of three strong bends whose points do not turn over, two fold between their points. On the third
    /// some edges only leave a point at more than a right angle to the next one, so it is drawn.
    #[test]
    fn a_strong_bend_is_refused_only_when_its_patches_fold() {
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 1.0)];
        let at = |x: f64, y: f64, width: f64, height: f64, rotation: f64| Placement { x, y, width, height, rotation };
        let square = node(image(400, 400, Affine::IDENTITY));
        for (bend, placement, folded) in [
            ([0.8, -0.3], at(0.5, 0.2, 2.6, 2.6, 260.0), Some(FOLDED)),
            ([0.9, -0.5], at(0.25, -0.75, 1.0, 0.5, 225.0), Some(FOLDED)),
            (
                [0.9462315279587412, -0.24293124558329304],
                at(1.5424830990423795, 0.8111780941006732, 2.6386684226116173, 1.54594970266976, 13.0421),
                None,
            ),
        ] {
            let spec = MockupSpec { corners, aspect: 1.0, bend, relief: None, placement };
            assert_eq!(spec.envelope(&square).err(), folded, "{bend:?}");
        }
    }

    /// A file's surface that passes the checks of its values and still has no mesh on its photo.
    #[test]
    fn a_surface_without_a_mesh_opens_as_plain_art() {
        let opened = |surface: MockupSpec| {
            let art = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), crate::Appearance::default_art());
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(art)],
                kind: Box::new(spec().envelope(&photo()).unwrap()),
                fidelity: crate::live::default_fidelity(),
                editing: false,
                options: EnvelopeOptions::NEW,
                frame: Box::new(Affine::IDENTITY),
            };
            let mut group = Node::group(NodeId(4), vec![Arc::new(photo()), Arc::new(Node::new(NodeId(3), envelope))]);
            group.extras_mut().mockup = Some(Box::new(surface));
            Node::from_value(serde_json::to_value(&group).unwrap()).unwrap()
        };
        let (group, unusable) = counting_unusable(|| opened(spec()));
        assert_eq!((group.extras().mockup.as_deref(), unusable), (Some(&spec()), 0));
        // The middle row of the mesh is on the surface's vanishing line.
        let corners = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(0.5, 1.0), Point::new(0.0, 1.0)];
        let vanished = MockupSpec { corners, aspect: 1.0, bend: [0.0; 2], relief: None, placement: Placement { y: -1.0, ..Placement::FULL } };
        assert_eq!((vanished.check(), vanished.envelope(&photo()).err()), (Ok(()), Some(VANISHED)));
        let (group, unusable) = counting_unusable(|| opened(vanished));
        assert_eq!((&group.extras().mockup, unusable), (&None, 1));
        assert_eq!(group.children().map(|c| c.iter().map(|n| n.id).collect()), Some(vec![NodeId(1), NodeId(3)]));
    }

    #[test]
    fn artwork_keeps_its_proportions_when_it_is_fitted() {
        for (art, surface) in [(2.0, 1.0), (0.5, 1.0), (1.0, 3.0), (4.0, 0.5)] {
            let p = Placement::FULL.fitting(art, surface);
            assert!((p.width * surface / p.height - art).abs() < 1e-9);
            assert!((p.width.max(p.height) - 1.0).abs() < 1e-9, "it fills the surface one way: {p:?}");
        }
        // Artwork of one shape after another does not shrink.
        let small = Placement { width: 0.4, height: 0.4, ..Placement::FULL };
        for invalid in [0.0, -1.0, f64::NAN] {
            assert_eq!(small.fitting(invalid, 2.0), small);
            assert_eq!(small.fitting(2.0, invalid), small);
        }
        let back = small.fitting(2.0, 1.0).fitting(0.5, 1.0).fitting(1.0, 1.0);
        assert!((back.width - 0.4).abs() < 1e-9 && (back.height - 0.4).abs() < 1e-9, "{back:?}");
        // Nor on a surface that is not square, where a side is another share across it than down it.
        for (art, surface) in [(3.0, 3.0), (0.5, 3.0), (2.0, 0.25)] {
            let first = Placement { width: 2.0, height: 2.0, ..Placement::FULL }.fitting(art, surface);
            let back = first.fitting(1.0, surface).fitting(0.2, surface).fitting(art, surface);
            assert!((back.width - first.width).abs() < 1e-9 && (back.height - first.height).abs() < 1e-9, "{first:?} {back:?}");
        }
        // Too thin for the surface: refused, not made thicker.
        for (art, surface) in [(2000.0, 1.0), (1.0 / 2000.0, 1.0)] {
            let placement = Placement::FULL.fitting(art, surface);
            assert!((placement.width / placement.height / art - 1.0).abs() < 1e-9, "{placement:?}");
            assert!(MockupSpec { placement, ..spec() }.check().is_err(), "{placement:?}");
        }
    }

    #[test]
    fn a_surface_is_saved_and_checked_on_reading() {
        let offsets = SurfaceOffsets::new(2, 1, vec![[0.25, -0.125], [0.0, 0.5]]).unwrap();
        let uncropped = Some(Uncropped { map: Affine::new([0.5, 0.0, 0.0, 0.25, 0.125, 0.5]), aspect: 1.5 });
        let spec = MockupSpec { bend: [0.25, 0.0], relief: Some(Relief { offsets, strength: 40.0, uncropped }), ..spec() };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(serde_json::from_value::<MockupSpec>(json.clone()).unwrap(), spec);
        for offsets in [serde_json::json!([0.1, 0.2, 0.3]), serde_json::json!([0.1, 0.2]), serde_json::json!([0.1, 0.2, 0.3, 9.0])] {
            let mut bad = json.clone();
            bad["relief"]["offsets"] = offsets;
            assert!(serde_json::from_value::<MockupSpec>(bad).is_err());
        }
    }

    /// The largest grid of relief there is is read from a file, and a surface with more
    /// values than that is left out without losing what follows it.
    #[test]
    fn a_surface_with_too_many_values_is_left_out_of_a_file() {
        #[derive(Deserialize)]
        struct File {
            #[serde(deserialize_with = "from_file")]
            mockup: Option<Box<MockupSpec>>,
            next: u32,
        }
        // Each surface left out is counted.
        let read = |mockup: &serde_json::Value| -> (Option<MockupSpec>, u32) {
            let text = serde_json::json!({"mockup": mockup, "next": 7}).to_string();
            let (file, unusable) = counting_unusable(|| serde_json::from_str::<File>(&text).unwrap());
            assert_eq!(unusable, usize::from(file.mockup.is_none() && !mockup.is_null()));
            (file.mockup.map(|m| *m), file.next)
        };
        assert_eq!(read(&serde_json::Value::Null), (None, 7));
        let offsets = SurfaceOffsets::new(MAX_GRID_SIDE, MAX_GRID_SIDE, vec![[0.25, -0.125]; MAX_GRID_SIDE * MAX_GRID_SIDE]).unwrap();
        let spec = MockupSpec { relief: Some(Relief { offsets, strength: 40.0, uncropped: None }), ..spec() };
        let mut json = serde_json::to_value(&spec).unwrap();
        assert_eq!(read(&json), (Some(spec), 7));
        // A relief of another kind is not taken for a surface without one.
        let mut text = json.clone();
        text["relief"] = "folds".into();
        assert_eq!(read(&text), (None, 7));
        // A setting this version does not know, too long to be one.
        json["more"] = serde_json::json!(vec![0; FILE_VALUES]);
        assert_eq!(read(&json), (None, 7));
        assert_eq!(read(&serde_json::json!(vec![0; 2 * FILE_VALUES])), (None, 7));
    }

    #[test]
    fn artwork_off_the_photo_gives_no_corners() {
        let image = photo();
        let corners = corners_under(&image, Rect::new(110.0, 70.0, 210.0, 120.0)).unwrap();
        assert!(on_page(corners[0]).distance(Point::new(110.0, 70.0)) < 1e-9 && on_page(corners[2]).distance(Point::new(210.0, 120.0)) < 1e-9);
        assert!(corners_under(&image, Rect::new(0.0, 70.0, 210.0, 120.0)).is_none());
    }
}
