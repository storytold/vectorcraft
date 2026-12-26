//! Gradient meshes: a mesh as the `.ai` reader reads one ([`crate::import`]'s `.ai` reader,
//! `mesh.rs` and `read/art.rs`' `end_mesh`).
//!
//! `/Mesh X!`, then on `%_` lines `value /key X#` entries: `2 /Version` (corners with an opacity; in
//! version 14 data `1 /Version`, corners without one), `/Cartesian /Type`, `[rows cols] /Size`,
//! `/Data` (the patches follow), and for each patch, row by row, its place `[row col] /P`, the color
//! space (`/DeviceGray`, `/DeviceRGB` or `/DeviceCMYK`) with `/CS` where it changes, its four
//! corners with `/N` and `/E`; then `/End X!`. A corner is `[color… opacity x y nx ny 1 px py 1]` in
//! art space (in a symbol's art, in the canvas's space turned y up about art space's origin there,
//! as an image's matrix in it is): its color (gray as lightness), its opacity, the point, the handle
//! towards the next corner and the handle towards the one before it, each with a weight of 1.
//! The corners go from the patch's top left mesh point to the one below it, then to the right, then
//! up: the first index of `/P` runs along the first edge. The mesh's transparency is set before it
//! (`0 XR`, `Xy`), its name and opacity mask follow `/End X!` in an `/ArtDictionary`, then `0 0 Xd`
//! and `6 () XW`.
//!
//! Each record is read back with the reader's mesh reading ([`crate::import::mesh_reads`], the
//! patches and how they join; not the rest of the `.ai` reader) before it is written: a mesh it
//! would read otherwise is written as its drawn look, as are meshes in a pattern's tiles. A mesh in
//! art cut to a clipping object is written whole, in a clipping group of the region it is cut to, as
//! an image there is. On a large canvas a mesh is written at the canvas's scale, as paths are. A
//! point in a Lab color is written in RGB, as a Lab fill is (in a CMYK document a point in an RGB or
//! Lab color is written in CMYK), and points are written without their swatches; a mesh whose
//! colors then mix to clearly other ones ([`same_between`]), or with a point in a Lab spot color or
//! in a Lab swatch's color that the written color can't show, is written as its drawn look. A reflected mesh, whose
//! patches all turn the negative way, is written with its columns in reverse order: it draws the
//! same patches, and reads back with each row's points in reverse order. A folded mesh, whose
//! corners turn different ways, is written as it is: where it covers itself, the patches and the
//! parts of a patch that come later in its order paint over the earlier ones. Reversing its columns
//! would change which part shows, so a folded mesh most of whose corners turn the negative way is
//! written as its drawn look.

use std::collections::HashMap;
use std::fmt::Write;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, Vec2};
use craft_pathops::BoolOp;
use vectorcraft_color::Color;
use vectorcraft_color::cms::delta_e76;
use vectorcraft_doc::live::{GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, MeshPoint};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{ColorMode, Document, NodeId, NodeKind};

use super::copies::anchor_count;
use super::{Writer, Xy};
use crate::ai_ops::{self, unit};
use crate::import::{MAX_MESH_SIDE, mesh_reads};
use crate::ps;

pub(in crate::ai_editing) const MESHES: &str = "gradient meshes with a point in a Lab spot color or in a Lab swatch's color that RGB can't show, with more than 256 rows or columns, folded meshes that are mostly turned over, meshes that would not open as they are drawn, and meshes in pattern tiles are written as their drawn look in the editing data for other apps";

const MESH_OPACITY_14: &str = "gradient meshes with a see-through point are written as their drawn look in the editing data for other apps: version 14 files hold no opacity for the points of a mesh";

/// The most anchors a region that clips a mesh holds before it is cut to where the mesh can paint
/// ([`region_over`]): many meshes in one clipping group each write their region.
const MAX_WHOLE_REGION: usize = 1000;

/// The places a mesh of the document is written in, on the layers or in a symbol's definition
/// ([`Writer::mesh_place`]): itself, its own drawn look, and those of a group that holds it and of a
/// group around that one, the deepest that groups with art styles nest.
pub(super) const PLACES: usize = 4;

#[cfg(test)]
thread_local! {
    /// How many mesh records [`Writer::mesh_record`] has built on this thread.
    pub(in crate::ai_editing) static MESH_RECORDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times a region has been cut to a mesh ([`region_over`]) on this thread.
    pub(in crate::ai_editing) static REGIONS_CUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does `m` have a point that isn't opaque?
fn see_through(m: &GradientMesh) -> bool {
    m.points.iter().any(|p| unit(p.opacity) < 1.0)
}

/// How far (in the document's units, at a scale of 1) a written point or handle's end may move:
/// coordinates are written to 4 decimals, which moves a point at most 0.00005 along each axis.
const SETTLE_POINT: f64 = 1e-4;
/// How far a written color channel or opacity may move: they are written to 4 decimals too.
const SETTLE_COLOR: f32 = 1e-4;
/// How far a color shown between two points may move: three 8-bit steps.
pub(super) const SETTLE_SHOWN: f32 = 3.0 / 255.0;
/// How far apart (a display channel) the corners of a patch without CMYK points may show for their mix
/// in RGB and in CMYK to show nearly the same ([`same_between`]). A channel shows (1 − ink) × (1 − black) with the device
/// formulas, so the two mixes differ by at most a quarter of what the corners' black does, which is
/// no more than the corners show: [`SETTLE_SHOWN`] at most.
const CLOSE_CORNERS: f32 = 4.0 * SETTLE_SHOWN;
/// How far (a CIE76 difference) a Lab swatch's color may move when it is written in RGB.
const SETTLE_LAB: f32 = 2.0;

/// The color space a corner's color is written in.
#[derive(Clone, Copy, PartialEq)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
}

impl Space {
    fn name(self) -> &'static str {
        match self {
            Space::Gray => "/DeviceGray",
            Space::Rgb => "/DeviceRGB",
            Space::Cmyk => "/DeviceCMYK",
        }
    }
}

impl Writer<'_> {
    /// The warning for mesh `m`, written as its drawn look.
    pub(super) fn mesh_drawn_why(&self, m: &GradientMesh) -> &'static str {
        if !self.version.holds(15) && see_through(m) { MESH_OPACITY_14 } else { MESHES }
    }

    /// May a freeform gradient be written as a mesh here? Not in art cut to a clipping object, in
    /// pattern tiles or on a large canvas.
    pub(super) fn meshes_here(&self) -> bool {
        self.meshes_live && self.clip.is_none() && self.defining.is_empty()
    }

    /// Is there room within the limits ([`Self::has_art_room`]) for mesh `m`, which is not one of the
    /// document's own, to be written here as a mesh, whole ([`Self::mesh_art`])? `None` when it isn't
    /// written as one here however much room there is.
    pub(super) fn mesh_fits(&self, m: &GradientMesh) -> Option<bool> {
        if !self.meshes_here() {
            return None;
        }
        self.mesh_art(NodeId(0), m).map(|a| a.record.is_some())
    }

    /// How mesh `m`, object `id`, is written as a mesh, or `None` when the reader would read it
    /// otherwise (it is then written as its drawn look). The room for its objects is checked before
    /// its corners are measured and its region is cut, and the room for all of it before its record is
    /// built, so a copy of a mesh past the object limit costs none of them. Such a copy is left out
    /// whole, also one of a folded mesh, which is written as its drawn look when there is room.
    pub(super) fn mesh_art(&self, id: NodeId, m: &GradientMesh) -> Option<MeshArt> {
        // Meshes in a pattern's definition are written as their drawn look: the reader reads a mesh
        // there in the tile's own space and an image there about the canvas point of art space's
        // origin, and no file at hand shows which of the two other apps read a mesh in. So are
        // meshes in a pattern's tiles cut to the shape they fill. (A mesh holds no objects, so it is
        // written as a mesh however deep it is nested.) A grid the reader doesn't read as one mesh is
        // left before its record is built.
        if !self.defining.is_empty()
            || (self.pattern_mask_art && self.clip.is_some())
            || !m.is_valid()
            || m.rows as usize > MAX_MESH_SIDE
            || m.cols as usize > MAX_MESH_SIDE
            || (!self.version.holds(15) && see_through(m))
        {
            return None;
        }
        // A point is written without its swatch. The drawn look keeps the ink of a Lab spot color, and
        // the Lab values of a Lab swatch that RGB (CMYK in a CMYK document) can't show.
        let lost = |p: &MeshPoint| {
            p.swatch.as_deref().and_then(|name| self.doc.swatch(name)).is_some_and(|sw| {
                let written = match ai_ops::in_mode(p.color, self.doc.color_mode) {
                    c @ Color::Cmyk { .. } => c,
                    c => {
                        let [r, g, b] = ai_ops::rgb_values(c);
                        Color::rgb(r, g, b)
                    }
                };
                sw.spot || delta_e76(written.to_lab(), p.color.to_lab()) > SETTLE_LAB
            })
        };
        if m.points.iter().any(|p| matches!(p.color, Color::Lab { .. }) && lost(p)) {
            return None;
        }
        // In a symbol's art, corners are written in the space an image's matrix is written in there.
        let to_art = if self.in_symbol { self.instance_space } else { self.to_art };
        let (first, own) = self.mesh_objects(id, patch_objects(m));
        // Without room for the mesh's own objects, or for one anchor of a region, it is left out
        // ([`Self::write_mesh`]) before its corners are measured and a region is cut for it. A mesh none
        // of whose region is near doesn't show, so it isn't art left out.
        let least = usize::from(self.clip.is_some());
        if !self.has_art_room(own, least) {
            let far = self.clip.as_ref().is_some_and(|c| !paintable(m).is_some_and(|reach| c.subpaths.iter().any(|sp| meets(sp, reach))));
            return Some(MeshArt { region: far.then(|| PathData::new(vec![])), objects: own, anchors: least, first, record: None });
        }
        // A mesh turns the positive way where it is written: from a patch's first corner, the second
        // (below it) then the fourth (beside it) go anticlockwise, y up. A reflected mesh, whose
        // patches all turn the other way, is written with its columns in reverse order, which turns
        // each of them the positive way and draws the same mesh.
        let positive = turns(m, to_art)?;
        let region = self.clip.as_ref().map(|c| region_over(c, m));
        let objects = own.saturating_add(region.as_ref().map_or(0, Self::cut_objects));
        let anchors = region.as_ref().map_or(0, |r| anchor_count(&r.subpaths));
        let unseen = region.as_ref().is_some_and(|r| r.subpaths.is_empty());
        let record = if unseen || !self.has_art_room(objects, anchors) { None } else { Some(self.mesh_record(m, positive, to_art)?) };
        Some(MeshArt { region, objects, anchors, first, record })
    }

    /// Whether mesh `id` of `patches` patches, written now, is the document's own written for the first
    /// time where the art being written is ([`Self::mesh_place`]), and how many objects it counts as.
    fn mesh_objects(&self, id: NodeId, patches: usize) -> (bool, usize) {
        let first = self.drawn == 0 && self.own_meshes.get(&id).and_then(|l| l.get(self.mesh_place())).is_some_and(|left| *left > 0);
        (first, if first { 1 } else { patches })
    }

    /// Room for mesh `id`, which counts as `objects` objects with a region of `anchors` anchors, taken
    /// ([`Self::take_art`]): the document's own mesh written for the `first` time where it is counts as
    /// a copy there afterwards.
    fn take_mesh(&mut self, id: NodeId, first: bool, objects: usize, anchors: usize) -> bool {
        if !self.take_art(objects, anchors) {
            return false;
        }
        let place = self.mesh_place();
        if first && let Some(left) = self.own_meshes.get_mut(&id).and_then(|l| l.get_mut(place)) {
            *left = left.saturating_sub(1);
            self.mesh_order.push((id, place));
        }
        true
    }

    /// Where the art being written is, as an index of an entry of [`Writer::own_meshes`]: 0 on the
    /// layers, [`PLACES`] in a symbol's definition (an instance baked into art on a layer keeps the
    /// ids of its symbol's objects), and more in the drawn look of an object with an art style, which
    /// is written beside the object: 1 more, and another for each object with an art style that holds
    /// that object ([`Writer::styled_around`]), up to the last place.
    fn mesh_place(&self) -> usize {
        let look = if self.in_look { self.styled_around.saturating_add(1).min(PLACES - 1) } else { 0 };
        PLACES * usize::from(self.in_symbol) + look
    }

    /// The record of mesh `m`, whose patches turn the positive way (`positive`) or the other way
    /// where `to_art` takes them, or `None` when the reader would read it otherwise.
    fn mesh_record(&self, m: &GradientMesh, positive: bool, to_art: Affine) -> Option<String> {
        #[cfg(test)]
        MESH_RECORDS.with(|c| c.set(c.get() + 1));
        let reversed;
        let m = match positive {
            true => m,
            false => {
                reversed = columns_reversed(m);
                &reversed
            }
        };
        // The points in the document's color model ([`ai_ops::in_mode`]).
        let mut held = m.clone();
        for p in &mut held.points {
            p.color = ai_ops::in_mode(p.color, self.doc.color_mode);
        }
        let (rows, cols) = (m.rows as usize, m.cols as usize);
        let at = |r: usize, c: usize| held.points.get(r * (cols + 1) + c);
        // Version 2: each corner has an opacity. Version 14 data has version 1, without them.
        let opacities = self.version.holds(15);
        let version = if opacities { 2 } else { 1 };
        let mut s = String::from("/Mesh X!\n");
        let _ = writeln!(s, "%_{version} /Version X#\n%_/Cartesian /Type X#\n%_[{rows} {cols}] /Size X#\n%_/Data X#");
        let mut space = None;
        for r in 0..rows {
            for c in 0..cols {
                let _ = writeln!(s, "%_[{r} {c}] /P X#");
                // From the top left point down, right and up; each with its handles towards the
                // next corner and the one before it.
                for (p, next, prev) in
                    [(at(r, c)?, H_DOWN, H_RIGHT), (at(r + 1, c)?, H_RIGHT, H_UP), (at(r + 1, c + 1)?, H_UP, H_LEFT), (at(r, c + 1)?, H_LEFT, H_DOWN)]
                {
                    corner(&mut s, &mut space, to_art, p, (next, prev), opacities)?;
                }
                s.push_str("%_/E X#\n");
            }
        }
        s.push_str("/End X!\n");
        let read = mesh_reads(s.as_bytes(), to_art.inverse())?;
        let tol = SETTLE_POINT * to_art.inverse().determinant().abs().sqrt().max(1.0);
        (same_mesh(&read, &held, tol) && same_between(&read, m, self.doc.color_mode)).then_some(s)
    }

    /// Mesh `id` written as `art` ([`Self::mesh_art`]): its transparency before it (`xy`), its
    /// record, and the block its name and opacity mask go before ([`Self::node`]). Where the art is
    /// cut to a region, the mesh is in a clipping group (`q`) of the part of it the mesh reaches
    /// ([`region_over`]), which is returned: it is ended ([`Self::end_mesh_cut`]) after the mesh's
    /// dictionary, which is written uncut. The group is shown and unlocked, and the mesh in it has
    /// its own state, so a hidden mesh that is shown again shows. A mesh the document holds is one
    /// object the first time it is written, besides the group's ([`Self::take_objects`]), and one the
    /// first time it is in the drawn look written beside an object with an art style. Each other copy
    /// of it (in a symbol instance written as its art, a live object's art, or the copies a
    /// Transform effect makes) counts as its patches, so the data of the copies stays bounded. So
    /// does a mesh that stands for a gradient along or across a stroke in distorted art. Nothing is
    /// written when there is no room, or when the mesh reaches none of the region, which hides it.
    pub(super) fn write_mesh(&mut self, id: NodeId, art: Option<MeshArt>, xy: Xy) -> Option<MeshCut> {
        let MeshArt { region, objects, anchors, first, record } = art?;
        if region.as_ref().is_some_and(|r| r.subpaths.is_empty()) || !self.take_mesh(id, first, objects, anchors) {
            return None;
        }
        // Built whenever there is room ([`Self::mesh_art`]).
        let record = record?;
        let cut = region.map(|region| {
            let (locked, hidden) = self.state.unwrap_or_default();
            self.state(false, false);
            let at_q = self.state;
            self.line("q");
            self.state(locked, hidden);
            MeshCut { region, clip: self.clip.take(), at_q }
        });
        self.set_object_xy(xy.object());
        self.body.push_str(&record);
        self.mesh_block();
        cut
    }

    /// The block a mesh's name and opacity mask go before ([`Self::node`]).
    fn mesh_block(&mut self) {
        self.block_start = self.body.len();
        self.line("0 0 Xd\n6 () XW");
        self.block_end = self.body.len();
    }

    /// Mesh `m`, object `id`, to be written with an art style ([`Self::with_style`]), which only art
    /// that isn't cut to a clipping object is; `None` when it is written as its drawn look
    /// ([`Self::mesh_art`]) or, with the limit's warning, there is no room for it.
    pub(super) fn styled_mesh(&mut self, id: NodeId, m: &GradientMesh) -> Option<StyledMesh> {
        let Some(record) = self.mesh_art(id, m)?.record else {
            self.warn(super::OBJECT_LIMIT);
            return None;
        };
        Some(StyledMesh { id, patches: patch_objects(m), record })
    }

    /// The drawn look of `mesh`, opaque ([`Self::write_mesh`]). Nothing is written when there is no
    /// room for it.
    pub(super) fn mesh_look(&mut self, mesh: &StyledMesh) {
        if self.write_styled_mesh(mesh, Xy::PLAIN) {
            self.mesh_block();
        }
    }

    /// `mesh` with its transparency before it (`xy`), without the state block: its art style follows
    /// its dictionary. False when there is no room for it.
    pub(super) fn write_styled_mesh(&mut self, mesh: &StyledMesh, xy: Xy) -> bool {
        let (first, objects) = self.mesh_objects(mesh.id, mesh.patches);
        if !self.take_mesh(mesh.id, first, objects, 0) {
            return false;
        }
        self.set_object_xy(xy.object());
        self.body.push_str(&mesh.record);
        true
    }

    /// End the clipping group of the mesh just written ([`Self::write_mesh`]), when it is in one: the
    /// region it is cut to, opaque, as its clipping path. The art after it is cut again.
    pub(super) fn end_mesh_cut(&mut self, cut: Option<MeshCut>) {
        let Some(MeshCut { region, clip, at_q }) = cut else { return };
        self.state(false, false);
        self.set_object_xy(Xy::OPAQUE);
        self.end_cut(&region, at_q);
        self.block_end = usize::MAX;
        self.clip = clip;
    }
}

/// The objects a mesh that isn't the document's own counts as ([`Writer::write_mesh`]): its patches.
pub(super) fn patch_objects(m: &GradientMesh) -> usize {
    (m.rows as usize).saturating_mul(m.cols as usize).max(1)
}

/// How many meshes `doc` holds on its layers and in its symbols' art, their opacity masks' art
/// included, by id, in each place one is written ([`Writer::mesh_place`]).
pub(in crate::ai_editing) fn own_meshes(doc: &Document) -> HashMap<NodeId, [usize; 2 * PLACES]> {
    let mut own = HashMap::new();
    let roots = doc.layers.iter().map(|n| (n, 0)).chain(doc.symbols.iter().map(|s| (&s.art, PLACES)));
    for (n, place) in roots {
        walk_with_masks(n, &mut |n| {
            if matches!(n.kind, NodeKind::Mesh(_)) {
                own.entry(n.id).or_insert([0; 2 * PLACES]).iter_mut().skip(place).take(PLACES).for_each(|left| *left += 1);
            }
        });
    }
    own
}

/// A mesh to be written with an art style ([`Writer::styled_mesh`]).
pub(super) struct StyledMesh {
    id: NodeId,
    patches: usize,
    record: String,
}

/// A mesh to be written as a mesh ([`Writer::mesh_art`]).
pub(super) struct MeshArt {
    /// The part of the region the art is cut to that the mesh reaches (`None` too when the mesh is
    /// left out before it is worked out).
    region: Option<PathData>,
    /// How many objects it counts as, its clipping group's included.
    objects: usize,
    /// The anchors of its region.
    anchors: usize,
    /// The document's own mesh, written for the first time.
    first: bool,
    /// Its record: `None` when there is no room for it, or when it reaches none of its region.
    record: Option<String>,
}

/// The clipping group a mesh is written in: the region that clips it, the region the art around it
/// is cut to ([`Writer::clip`]), and the locked and hidden state the group's `Q` sets back.
pub(super) struct MeshCut {
    region: PathData,
    clip: Option<PathData>,
    at_q: Option<(bool, bool)>,
}

/// The box `m` can paint in. A patch is the sum of its two pairs of sides less its corners, each in the
/// box of the mesh's points and handles, so it stays within that box's size of it on every side.
fn paintable(m: &GradientMesh) -> Option<Rect> {
    m.bounds().map(|b| b.inflate(b.width(), b.height()))
}

/// Whether the box of the points and handles of `sp` meets `reach`.
fn meets(sp: &SubPath, reach: Rect) -> bool {
    let points = sp.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]);
    points
        .map(|p| Rect::from_points(p, p))
        .reduce(|a, b| a.union(b))
        .is_some_and(|s| s.x0 <= reach.x1 && s.x1 >= reach.x0 && s.y0 <= reach.y1 && s.y1 >= reach.y0)
}

/// The subpaths of `region` whose boxes meet the box `m` can paint in ([`paintable`]). A subpath
/// encloses only points in its box, so the mesh shows the same cut to these alone; without any, it
/// doesn't show. Subpaths of more than [`MAX_WHOLE_REGION`] anchors in all are cut to that box, and
/// kept whole where they can't be.
fn region_over(region: &PathData, m: &GradientMesh) -> PathData {
    #[cfg(test)]
    REGIONS_CUT.with(|c| c.set(c.get() + 1));
    let Some(reach) = paintable(m) else { return PathData::new(vec![]) };
    let near = PathData::new(region.subpaths.iter().filter(|sp| meets(sp, reach)).cloned().collect());
    if near.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>() <= MAX_WHOLE_REGION {
        return near;
    }
    let reach = craft_geom::shapes::rectangle(reach);
    craft_pathops::try_boolean(&near, FillRule::NonZero, &reach, FillRule::NonZero, BoolOp::Intersect, craft_pathops::DEFAULT_PRECISION)
        .unwrap_or(near)
}

/// Whether `m` can be written as it is where `to_art` takes it (`Some(true)`) or with its columns
/// in reverse order (`Some(false)`), by which way each patch turns at each of its four corners, from
/// its top left point to the one below it, then right and up, y up. As it is, when at least as many
/// turn anticlockwise as clockwise (both in a mesh with a patch folded across itself, or patches
/// folded over each other); reversed, when they turn clockwise only. `None` when most, but not all,
/// turn clockwise, or no corner has an angle. Each corner is measured twice: along the straight lines
/// to the next corners, and along its handles (towards the next corners where a handle is zero),
/// where the patch's edges leave it. A corner with no angle, as in a patch of no width, counts for
/// neither way.
fn turns(m: &GradientMesh, to_art: Affine) -> Option<bool> {
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    let at = |r: usize, c: usize| m.points.get(r * (cols + 1) + c);
    let (mut positive, mut negative) = (0usize, 0usize);
    for r in 0..rows {
        for c in 0..cols {
            // Each corner with the slots of its handles towards the next corner and the one before it.
            let corners =
                [(at(r, c)?, H_DOWN, H_RIGHT), (at(r + 1, c)?, H_RIGHT, H_UP), (at(r + 1, c + 1)?, H_UP, H_LEFT), (at(r, c + 1)?, H_LEFT, H_DOWN)];
            for i in 0..4 {
                let (before, (here, next, prev), after) = (corners[(i + 3) % 4].0, corners[i], corners[(i + 1) % 4].0);
                let line = |to: &MeshPoint| to_art * to.p - to_art * here.p;
                let along = |h: usize, to: &MeshPoint| -> Option<Vec2> {
                    let h = *here.handles.get(h)?;
                    Some(if h == Vec2::ZERO { line(to) } else { to_art * (here.p + h) - to_art * here.p })
                };
                for cross in [line(after).cross(line(before)), along(next, after)?.cross(along(prev, before)?)] {
                    positive += usize::from(cross > 0.0);
                    negative += usize::from(cross < 0.0);
                }
            }
        }
    }
    match (positive, negative) {
        (0, 0) => None,
        (0, _) => Some(false),
        _ => (positive >= negative).then_some(true),
    }
}

/// `m` with its columns in reverse order: each row's points from the last to the first, each
/// point's handles to the right and left swapped. It draws the same mesh.
fn columns_reversed(m: &GradientMesh) -> GradientMesh {
    let width = m.cols as usize + 1;
    let points = m
        .points
        .chunks(width)
        .flat_map(|row| {
            row.iter().rev().map(|p| {
                let mut p = p.clone();
                p.handles.swap(H_RIGHT, H_LEFT);
                p
            })
        })
        .collect();
    GradientMesh { rows: m.rows, cols: m.cols, points }
}

/// A corner `p` of a patch: its color space when it changes (in `space`), then `[color… opacity x y
/// nx ny 1 px py 1] /N X#` (the opacity only `with_opacity`) with its handles `next` and `prev`,
/// `to_art` taking the document to the space the corners are written in.
fn corner(s: &mut String, space: &mut Option<Space>, to_art: Affine, p: &MeshPoint, (next, prev): (usize, usize), with_opacity: bool) -> Option<()> {
    let (sp, values): (Space, Vec<f32>) = match p.color {
        // The format's gray is lightness.
        Color::Gray { k } => (Space::Gray, vec![1.0 - unit(k)]),
        // The reader reads no Lab mesh colors: a Lab color is written in the working RGB space, as a
        // Lab fill is.
        color @ (Color::Rgb { .. } | Color::Lab { .. }) => (Space::Rgb, ai_ops::rgb_values(color).to_vec()),
        Color::Cmyk { c, m, y, k } => (Space::Cmyk, vec![unit(c), unit(m), unit(y), unit(k)]),
    };
    if *space != Some(sp) {
        let _ = writeln!(s, "%_{} /CS X#", sp.name());
        *space = Some(sp);
    }
    let art = |q: Point| to_art * q;
    let (at, n, b) = (art(p.p), art(p.p + *p.handles.get(next)?), art(p.p + *p.handles.get(prev)?));
    s.push_str("%_[");
    for v in values {
        ps::push_num(s, f64::from(v));
        s.push(' ');
    }
    if with_opacity {
        ps::push_num(s, f64::from(unit(p.opacity)));
        s.push(' ');
    }
    for v in [at.x, at.y, n.x, n.y] {
        ps::push_num(s, v);
        s.push(' ');
    }
    s.push('1');
    for v in [b.x, b.y] {
        s.push(' ');
        ps::push_num(s, v);
    }
    s.push_str(" 1] /N X#\n");
    Some(())
}

/// Whether `read` is `m` as written: the same grid, each point within `tol` of its place, each
/// handle that points into the grid within `tol` (the reader gives the others none, and they draw
/// nothing), each color as written ([`same_color`]), and each opacity within [`SETTLE_COLOR`].
fn same_mesh(read: &GradientMesh, m: &GradientMesh, tol: f64) -> bool {
    if (read.rows, read.cols) != (m.rows, m.cols) || read.points.len() != m.points.len() {
        return false;
    }
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    let near = |a: Point, b: Point| (a - b).hypot() <= tol * (1.0 + 1e-9 * a.to_vec2().hypot());
    read.points.iter().zip(&m.points).enumerate().all(|(i, (a, b))| {
        let (r, c) = (i / (cols + 1), i % (cols + 1));
        let inside = [c < cols, c > 0, r < rows, r > 0];
        let handles = [H_RIGHT, H_LEFT, H_DOWN, H_UP].iter().zip(inside).all(|(&h, inside)| {
            !inside || near(a.p + a.handles.get(h).copied().unwrap_or(Vec2::ZERO), b.p + b.handles.get(h).copied().unwrap_or(Vec2::ZERO))
        });
        near(a.p, b.p) && handles && same_color(&a.color, &b.color) && (a.opacity - unit(b.opacity)).abs() <= SETTLE_COLOR
    })
}

/// Whether `read`, whose points are `m`'s as written in color mode `mode` ([`same_mesh`]), shows the
/// colors of `m`'s patches between their points, as `mode` has them ([`ai_ops::in_mode`]), within
/// [`SETTLE_SHOWN`] a channel at every eighth of the way along and across each patch. Two kinds of
/// patches can mix otherwise. In one with both a swatch-linked point and a Lab point, points linked
/// to one swatch, and white ones beside them, mix in the swatch's color model, and as written they
/// mix in RGB: a dark, saturated Lab swatch beside a light tint of it mixes to other colors there.
/// In a CMYK document, one with an RGB or Lab point mixes in RGB, and as written in CMYK; where its
/// corners show colors within [`CLOSE_CORNERS`] a channel, the two mixes show nearly the same, and it isn't
/// looked at, as each color in between takes a separation of its own. One that also has a CMYK point
/// is always looked at: black in C, M and Y shows as black ink does, and halfway they mix to a gray.
fn same_between(read: &GradientMesh, m: &GradientMesh, mode: ColorMode) -> bool {
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    let at = |r: usize, c: usize| m.points.get(r * (cols + 1) + c);
    (0..rows).all(|r| {
        (0..cols).all(|c| {
            let corners = [at(r, c), at(r, c + 1), at(r + 1, c), at(r + 1, c + 1)];
            let any = |is: fn(&MeshPoint) -> bool| corners.iter().any(|p| p.is_some_and(is));
            let one_color = corners.windows(2).all(|w| w[0].map(|p| p.color) == w[1].map(|p| p.color));
            let lab = any(|p| matches!(p.color, Color::Lab { .. }));
            let linked_lab = lab && any(|p| p.swatch.is_some());
            let converted = mode == ColorMode::Cmyk && (lab || any(|p| matches!(p.color, Color::Rgb { .. })));
            if one_color || !(converted || linked_lab) {
                return true;
            }
            if !linked_lab && !any(|p| matches!(p.color, Color::Cmyk { .. })) {
                let shown = corners.map(|p| p.map_or([0.0; 3], |p| p.color.to_rgb()));
                let spread = |i: usize| shown.iter().map(|c| c[i]).fold(0.0, f32::max) - shown.iter().map(|c| c[i]).fold(1.0, f32::min);
                if (0..3).all(|i| spread(i) <= CLOSE_CORNERS) {
                    return true;
                }
            }
            (0..81u8).all(|i| {
                let (u, v) = (f64::from(i % 9) / 8.0, f64::from(i / 9) / 8.0);
                let want = ai_ops::in_mode(m.color_at(r, c, u, v).0, mode).to_rgb();
                let shown = read.color_at(r, c, u, v).0.to_rgb();
                shown.iter().zip(want).all(|(a, b)| (a - b).abs() <= SETTLE_SHOWN)
            })
        })
    })
}

/// Whether `a` is `color` as written: the same model (RGB for a Lab color), each channel within
/// [`SETTLE_COLOR`] of `color`'s clamped to 0 to 1.
fn same_color(a: &Color, color: &Color) -> bool {
    let close = |x: &[f32], y: &[f32]| x.iter().zip(y).all(|(x, y)| (x - unit(*y)).abs() <= SETTLE_COLOR);
    match (a, color) {
        (Color::Gray { k }, Color::Gray { k: k2 }) => close(&[*k], &[*k2]),
        (Color::Rgb { r, g, b }, Color::Rgb { .. } | Color::Lab { .. }) => close(&[*r, *g, *b], &ai_ops::rgb_values(*color)),
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => close(&[*c, *m, *y, *k], &[*c2, *m2, *y2, *k2]),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mesh's clipping group holds the subpaths of its region that the mesh may paint in: the box
    /// around it and one in it, not the ones farther from the mesh than it is wide or high.
    #[test]
    fn a_mesh_is_cut_to_the_parts_of_its_region_it_reaches() {
        let square = |x: f64, y: f64, side: f64| craft_geom::shapes::rectangle(Rect::new(x, y, x + side, y + side)).subpaths;
        let points = (0..4)
            .map(|i| MeshPoint::new(Point::new(f64::from(i % 2) * 20.0, f64::from(i / 2) * 30.0), Color::BLACK, 1.0, [Vec2::ZERO; 4]))
            .collect();
        let mesh = GradientMesh { rows: 1, cols: 1, points };
        let (around, inside) = (square(-100.0, -100.0, 300.0), square(5.0, 5.0, 5.0));
        let far = [square(45.0, 0.0, 10.0), square(0.0, 65.0, 10.0), square(-35.0, 0.0, 10.0), square(0.0, -45.0, 10.0)];
        let near = [around, inside].concat();
        let region = PathData::new([far.concat(), near.clone()].concat());
        assert_eq!(region_over(&region, &mesh), PathData::new(near));
        assert_eq!(region_over(&PathData::new(far.concat()), &mesh), PathData::new(vec![]));
    }

    /// A region of more anchors than [`MAX_WHOLE_REGION`] is cut to the box a mesh can paint in: a
    /// saw 4,000 wide with a tooth every 2 keeps the part of it over a mesh 20 wide.
    #[test]
    fn a_detailed_region_is_cut_to_where_its_mesh_paints() {
        let teeth = (0..=4000).map(|x| Point::new(f64::from(x), if x % 2 == 0 { 0.0 } else { 5.0 }));
        let saw: Vec<Point> = teeth.chain([Point::new(4000.0, 200.0), Point::new(0.0, 200.0)]).collect();
        let region = PathData::new(vec![SubPath::polyline(&saw, true)]);
        let points = (0..4)
            .map(|i| MeshPoint::new(Point::new(f64::from(i % 2) * 20.0 + 1000.0, f64::from(i / 2) * 30.0), Color::BLACK, 1.0, [Vec2::ZERO; 4]))
            .collect();
        let cut = region_over(&region, &GradientMesh { rows: 1, cols: 1, points });
        let anchors: usize = cut.subpaths.iter().map(|sp| sp.anchors.len()).sum();
        assert!((60..=100).contains(&anchors), "{anchors} anchors");
        let b = cut.bounds().unwrap();
        // The mesh's box and its size again on every side.
        assert!((b.x0 - 980.0).abs() < 0.1 && (b.x1 - 1040.0).abs() < 0.1 && b.y0.abs() < 0.1 && (b.y1 - 60.0).abs() < 0.1, "{b:?}");
    }
}
