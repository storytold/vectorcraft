//! Gradient meshes: a mesh as the `.ai` reader reads one ([`crate::import`]'s `.ai` reader,
//! `mesh.rs` and `read/art.rs`' `end_mesh`).
//!
//! `/Mesh X!`, then on `%_` lines `value /key X#` entries: `2 /Version` (corners with an opacity; in
//! version 14 data `1 /Version`, corners without one), `/Cartesian /Type`, `[rows cols] /Size`,
//! `/Data` (the patches follow), and for each patch, row by row, its place `[row col] /P`, the color
//! space (`/DeviceGray`, `/DeviceRGB`, `/DeviceCMYK` or a named color) with `/CS` where it changes,
//! its four corners with `/N` and `/E`; then `/End X!`. A named color is `[c m y k /DeviceCMYK (name)
//! /Spot]` or `[r g b /DeviceRGB (name) /Spot]` for a spot swatch, `/Process` for a global process one.
//! A corner is `[color… opacity x y nx ny 1 px py 1]` in art space (in a symbol's art, in the canvas's
//! space turned y up about art space's origin there, as an image's matrix in it is): its color (gray
//! as lightness; in a named color, its tint, 1 for the full color), its opacity, the point, the handle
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
//! point linked to a spot or global process swatch is written in the swatch's named color at its tint
//! ([`MeshInk`]). A mesh in the tints of a CMYK ink's RGB color has the ink in its RGB form, and one in
//! its CMYK tints in the CMYK form; one with both is written as its drawn look. The reader reads no Lab
//! colors in a mesh: a point in a Lab color, also one linked
//! to a Lab global swatch, is written in RGB, as a Lab fill is (in a CMYK document a point in an RGB
//! or Lab color is written in CMYK). A mesh whose colors then mix to clearly other ones or that mixes
//! two spot colors ([`same_between`]), or with a point in a Lab spot color or in a Lab swatch's color
//! that the written color can't show, is written as its drawn look. A reflected mesh, whose
//! patches all turn the negative way, is written with its columns in reverse order: it draws the
//! same patches, and reads back with each row's points in reverse order. A folded mesh, whose
//! corners turn different ways, is written as it is: where it covers itself, the patches and the
//! parts of a patch that come later in its order paint over the earlier ones. Reversing its columns
//! would change which part shows, so a folded mesh most of whose corners turn the negative way is
//! written as its drawn look.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, Vec2};
use craft_pathops::BoolOp;
use vectorcraft_color::cms::delta_e76;
use vectorcraft_color::swatch::{REGISTRATION, Swatch};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{GradientMesh, H_DOWN, H_LEFT, H_RIGHT, H_UP, MeshPoint};
use vectorcraft_doc::overprint::is_white;
use vectorcraft_doc::swatches::walk_with_mask_uses;
use vectorcraft_doc::{ColorMode, Document, Node, NodeId, NodeKind};

use super::copies::anchor_count;
use super::{Writer, Xy};
use crate::ai_ops::{self, unit};
use crate::import::{MAX_MESH_LINK_BYTES, MAX_MESH_SIDE, mesh_links_swatch, mesh_reads, short_swatch_name};
use crate::ps;

pub(in crate::ai_editing) const MESHES: &str = "gradient meshes with a point in Registration, in a Lab spot color or in a Lab swatch's color that RGB can't show, that mix two spot colors, with more than 256 rows or columns, folded meshes that are mostly turned over, meshes that would not open as they are drawn, and meshes in pattern tiles are written as their drawn look in the editing data for other apps";
pub(in crate::ai_editing) const MESH_LINKS: &str = "some gradient mesh points are written without their global swatch links in the editing data for other apps: the points keep their colors, and editing the swatch there does not change them";

const MESH_OPACITY_14: &str = "gradient meshes with a see-through point are written as their drawn look in the editing data for other apps: version 14 files hold no opacity for the points of a mesh";

/// The most bytes of named color spaces ([`MeshInk::space`]) written in the record of one mesh, which
/// writes one again at each change of color space.
const MAX_SPACE_BYTES: usize = 16 * 1024 * 1024;

/// The most anchors a region that clips a mesh holds before it is cut to where the mesh can paint
/// ([`region_over`]): many meshes in one clipping group each write their region.
const MAX_WHOLE_REGION: usize = 1000;

/// The places a mesh of the document is written in, on the layers or in a symbol's definition
/// ([`Writer::art_place`]): itself, its own drawn look, and those of a group that holds it and of a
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

/// A spot or global process swatch as the corners linked to it are written: in its named color at
/// their tints.
struct MeshInk {
    /// The color space: `[c m y k /DeviceCMYK (name) /Spot]`, or `[r g b /DeviceRGB …`, `/Process`
    /// for a global process color.
    space: String,
    /// The swatch's name as the reader reads it.
    name: String,
    /// The swatch's color.
    own: Color,
    /// The color as the reader reads it from `space`.
    full: Color,
    /// The RGB color its tints below 100% are mixed from ([`ai_ops::rgb_ink`]), also one that is its own.
    rgb: Option<Color>,
    spot: bool,
}

impl MeshInk {
    /// Whether `p`, linked to this swatch, shows its color at its tint: below 100%, the tint of its RGB
    /// color where it is written in that, as the reader shows it.
    fn shows(&self, p: &MeshPoint) -> bool {
        let tint = unit(p.tint);
        shows_tint(p, self.rgb.filter(|_| tint < 1.0).unwrap_or(self.own).tinted(tint))
    }

    /// Write an ink with an RGB color for a mesh in which it has the tints of that color (`in_rgb`), in the
    /// RGB form of its color space, or for one in its CMYK tints, in the CMYK form. The reader shows each
    /// form in its own tints, whatever the swatch's are.
    fn take_form(&mut self, in_rgb: bool) {
        match self.rgb {
            Some(rgb) if in_rgb => {
                let mut space = String::from("[");
                ps::push_nums(&mut space, &ai_ops::rgb_values(rgb).map(f64::from));
                let _ = write!(space, "/DeviceRGB {} /Spot]", ps::bytes(self.name.as_bytes()));
                (self.space, self.full) = (space, rgb);
            }
            _ => self.rgb = None,
        }
    }
}

/// Whether `p` shows `tint`, the tint of its swatch: that color, or one of its model that looks alike.
fn shows_tint(p: &MeshPoint, tint: Color) -> bool {
    p.color == tint || (p.color.model() == tint.model() && shows_alike(p.color, tint))
}

/// Whether `a` and `b` show within [`SETTLE_SHOWN`] of each other in each channel.
fn shows_alike(a: Color, b: Color) -> bool {
    a.to_rgb().iter().zip(b.to_rgb()).all(|(a, b)| (a - b).abs() <= SETTLE_SHOWN)
}

/// A swatch that points of a mesh are linked to, as [`Writer::mesh_swatch`] has it.
struct MeshSwatch {
    /// `None` when a point in it is written without its swatch.
    ink: Option<MeshInk>,
    /// It is an ink that a plain color loses: a spot color, or Registration.
    keep: bool,
    global: bool,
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

    /// How `n` is written as a mesh ([`Self::mesh_art`]). `None` for an object that is no mesh too.
    #[inline(never)]
    pub(super) fn live_mesh(&self, n: &Node) -> Option<Box<MeshArt>> {
        let NodeKind::Mesh(m) = &n.kind else { return None };
        self.mesh_art(n.id, m).map(Box::new)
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
        // A point in a Lab color is written without its swatch. The drawn look keeps the ink of a Lab
        // spot color, and the Lab values of a Lab swatch that RGB (CMYK in a CMYK document) can't show.
        let lost = |p: &MeshPoint| {
            p.swatch.as_deref().and_then(|name| self.mesh_palette_swatch(name)).is_some_and(|sw| {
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
    /// time where the art being written is ([`Self::art_place`]), and how many objects it counts as.
    fn mesh_objects(&self, id: NodeId, patches: usize) -> (bool, usize) {
        let first = self.drawn == 0 && self.own_meshes.get(&id).and_then(|l| l.get(self.art_place())).is_some_and(|left| *left > 0);
        (first, if first { 1 } else { patches })
    }

    /// Room for mesh `id`, which counts as `objects` objects with a region of `anchors` anchors, taken
    /// ([`Self::take_art`]): the document's own mesh written for the `first` time where it is counts as
    /// a copy there afterwards.
    fn take_mesh(&mut self, id: NodeId, first: bool, objects: usize, anchors: usize) -> bool {
        if !self.take_art(objects, anchors) {
            return false;
        }
        let place = self.art_place();
        if first && let Some(left) = self.own_meshes.get_mut(&id).and_then(|l| l.get_mut(place)) {
            *left = left.saturating_sub(1);
            self.mesh_order.push((id, place));
        }
        true
    }

    /// Where the art being written is, as an index of an entry of [`Writer::own_meshes`] and
    /// [`Writer::own_names`]: 0 on the layers and in the definition of a pattern or a brush, [`PLACES`]
    /// in a symbol's definition (an instance baked into art on a layer keeps the ids of its symbol's
    /// objects), and more in the drawn look of an object with an art style, which is written beside the
    /// object: 1 more, and another for each object with an art style that holds that object
    /// ([`Writer::styled_around`]), up to the last place.
    pub(super) fn art_place(&self) -> usize {
        let look = if self.in_look { self.styled_around.saturating_add(1).min(PLACES - 1) } else { 0 };
        PLACES * usize::from(self.in_symbol) + look
    }

    /// The first swatch named `name` in the active document, or the built-in Registration swatch.
    fn mesh_palette_swatch(&self, name: &str) -> Option<&Swatch> {
        let doc = self.doc;
        let mut palettes = self.mesh_palettes.borrow_mut();
        let palette = palettes.entry(std::ptr::from_ref(doc)).or_insert_with(|| {
            let mut swatches = HashMap::new();
            for swatch in doc.swatches_iter() {
                swatches.entry(swatch.name.as_str()).or_insert(swatch);
            }
            swatches
        });
        palette.get(name).copied().or_else(|| (name == REGISTRATION).then(vectorcraft_color::swatch::registration))
    }

    /// How points linked to the swatch `name` are written. The reader links a corner to a spot or
    /// global process swatch of a CMYK or RGB color by its name ([`mesh_links_swatch`]). In a CMYK
    /// document an RGB swatch is written by its CMYK equivalent, as the reader reads its swatch there. A
    /// gray one is written as black ink, where the CMYK profile shows its tints as it does. The color
    /// space holds the name as the reader shortens it ([`short_swatch_name`]), which it reads as it is.
    fn mesh_swatch(&self, name: &str) -> MeshSwatch {
        if name == REGISTRATION {
            return MeshSwatch { ink: None, keep: true, global: false };
        }
        let swatch = self.mesh_palette_swatch(name);
        let global = swatch.is_some_and(|s| s.global);
        let Some((own, spot)) = swatch.and_then(ai_ops::swatch_full_color) else { return MeshSwatch { ink: None, keep: false, global } };
        let read_name = short_swatch_name(name).unwrap_or_else(|| name.to_string());
        let written = |v: f32| ps::written(f64::from(unit(v))) as f32;
        let full = match own {
            Color::Lab { .. } => None,
            Color::Gray { k } => {
                let black = Color::cmyk(0.0, 0.0, 0.0, written(k));
                (1..=8u8).map(|i| f32::from(i) / 8.0).all(|t| shows_alike(black.tinted(t), own.tinted(t))).then_some(black)
            }
            Color::Cmyk { c, m, y, k } => Some(Color::cmyk(written(c), written(m), written(y), written(k))),
            Color::Rgb { .. } => Some(ai_ops::in_mode(ai_ops::as_written(own), self.doc.color_mode)),
        };
        let ink = full.filter(|_| mesh_links_swatch(&read_name, spot)).map(|full| {
            let mut space = String::from("[");
            let model = match full {
                Color::Rgb { r, g, b } => {
                    ps::push_nums(&mut space, &[r, g, b].map(f64::from));
                    "/DeviceRGB"
                }
                _ => {
                    ps::push_nums(&mut space, &full.to_cmyk().map(f64::from));
                    "/DeviceCMYK"
                }
            };
            let kind = if spot { "/Spot" } else { "/Process" };
            let _ = write!(space, "{model} {} {kind}]", ps::bytes(read_name.as_bytes()));
            // An ink that the swatch itself has in RGB is written in CMYK too in a CMYK document.
            let rgb = match own {
                Color::Rgb { .. } if spot && self.doc.color_mode == ColorMode::Cmyk => Some(ai_ops::as_written(own)),
                _ => ai_ops::rgb_ink(self.doc, name),
            };
            MeshInk { space, name: read_name, own, full, rgb, spot }
        });
        MeshSwatch { ink, keep: spot, global }
    }

    /// The record of mesh `m`, whose patches turn the positive way (`positive`) or the other way where
    /// `to_art` takes them. Its points are written without swatches if keeping their links could exceed
    /// the reader's swatch name budget in some reading order, or if its named color spaces take more
    /// than [`MAX_SPACE_BYTES`]. Returns `None` if the reader would read the mesh differently or if a
    /// point's ink can't be written, including a spot ink past those limits.
    fn mesh_record(&self, m: &GradientMesh, positive: bool, to_art: Affine) -> Option<MeshRecord> {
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
        // Each swatch the points are linked to, looked up once.
        let mut swatches: HashMap<&str, MeshSwatch> = HashMap::new();
        for name in m.points.iter().filter_map(|p| p.swatch.as_deref()) {
            swatches.entry(name).or_insert_with(|| self.mesh_swatch(name));
        }
        // The inks with an RGB color that a point has another tint of than a CMYK one.
        let mut in_rgb: HashSet<&str> = HashSet::new();
        for p in m.points.iter().filter(|p| unit(p.tint) < 1.0) {
            if let Some(name) = p.swatch.as_deref()
                && let Some(ink) = swatches.get(name).and_then(|s| s.ink.as_ref()).filter(|ink| ink.rgb.is_some())
                && (matches!(ink.own, Color::Rgb { .. }) || !shows_tint(p, ink.own.tinted(unit(p.tint))))
            {
                in_rgb.insert(name);
            }
        }
        for (name, swatch) in &mut swatches {
            if let Some(ink) = &mut swatch.ink {
                ink.take_form(in_rgb.contains(name));
            }
        }
        let swatch_of = |p: &MeshPoint| p.swatch.as_deref().and_then(|name| swatches.get(name));
        let mut inks: Vec<Option<&MeshInk>> = m.points.iter().map(|p| swatch_of(p).and_then(|s| s.ink.as_ref()).filter(|ink| ink.shows(p))).collect();
        let (need, mut link_bytes, space_bytes) = ink_bytes(m, &inks);
        let mut link_spare = need.saturating_sub(link_bytes);
        // Any mesh can be read last, so reserve the largest excess over the kept bytes.
        let total = self.mesh_link_bytes.saturating_add(link_bytes).saturating_add(self.mesh_link_spare.max(link_spare));
        if total > MAX_MESH_LINK_BYTES || space_bytes > MAX_SPACE_BYTES {
            inks.fill(None);
            link_bytes = 0;
            link_spare = 0;
        }
        // The points as the reader joins them: in the color of the swatch at the tint, or in the
        // document's color model ([`ai_ops::in_mode`]).
        let mut held = m.clone();
        let mut lost_links = false;
        for ((p, held), &ink) in m.points.iter().zip(&mut held.points).zip(&inks) {
            let swatch = swatch_of(p);
            if ink.is_none() && swatch.is_some_and(|s| s.keep) {
                return None;
            }
            match ink {
                Some(ink) => {
                    let tint = unit(p.tint);
                    (held.color, held.swatch, held.tint) = (ink.full.tinted(tint), Some(ink.name.clone()), tint);
                }
                None => {
                    lost_links |= swatch.is_some_and(|s| s.global);
                    (held.color, held.swatch, held.tint) = (ai_ops::in_mode(p.color, self.doc.color_mode), None, 1.0);
                }
            }
        }
        let (rows, cols) = (m.rows as usize, m.cols as usize);
        let at = |r: usize, c: usize| {
            let i = r * (cols + 1) + c;
            Some((held.points.get(i)?, inks.get(i).copied().flatten()))
        };
        // Version 2: each corner has an opacity. Version 14 data has version 1, without them.
        let opacities = self.version.holds(15);
        let version = if opacities { 2 } else { 1 };
        let mut s = String::from("/Mesh X!\n");
        let _ = writeln!(s, "%_{version} /Version X#\n%_/Cartesian /Type X#\n%_[{rows} {cols}] /Size X#\n%_/Data X#");
        let mut space = "";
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
        (same_mesh(&read, &held, tol) && same_between(&read, m, &inks, self.doc.color_mode)).then_some(MeshRecord {
            text: s,
            lost_links,
            link_bytes,
            link_spare,
        })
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
    /// Writing a mesh charges its kept swatch name bytes and raises the spare for its temporary need.
    #[inline(never)]
    pub(super) fn write_mesh(&mut self, id: NodeId, art: Option<Box<MeshArt>>, xy: Xy) -> Option<Box<MeshCut>> {
        let MeshArt { region, objects, anchors, first, record } = *art?;
        if region.as_ref().is_some_and(|r| r.subpaths.is_empty()) || !self.take_mesh(id, first, objects, anchors) {
            return None;
        }
        // Built whenever there is room ([`Self::mesh_art`]).
        let record = record?;
        self.warn_unmarked_art();
        self.charge_links(&record);
        let cut = region.map(|region| {
            let (locked, hidden) = self.state.unwrap_or_default();
            self.state(false, false);
            let at_q = self.state;
            self.line("q");
            self.state(locked, hidden);
            MeshCut { region, clip: self.clip.take(), at_q }
        });
        self.set_object_xy(xy.object());
        self.body.push_str(&record.text);
        self.mesh_block();
        cut.map(Box::new)
    }

    /// Charges the kept swatch name bytes of a mesh written as `record`, and raises the spare for its
    /// temporary need.
    fn charge_links(&mut self, record: &MeshRecord) {
        self.mesh_link_bytes = self.mesh_link_bytes.saturating_add(record.link_bytes);
        self.mesh_link_spare = self.mesh_link_spare.max(record.link_spare);
        if record.lost_links {
            self.warn(MESH_LINKS);
        }
    }

    /// The block a mesh's name and opacity mask go before ([`Self::node`]).
    fn mesh_block(&mut self) {
        self.block_start = self.body.len();
        self.line("0 0 Xd\n6 () XW");
        self.block_end = self.body.len();
    }

    /// Mesh `m`, object `id`, to be written with an art style ([`Self::with_style`]), which only art
    /// that isn't cut to a clipping object is; `None` when it is written as its drawn look
    /// ([`Self::mesh_art`]) or, with the limit's warning, there is no room for it. The object holds the
    /// mesh twice, in its drawn look too, so the swatch names of both have to fit in the reader's budget.
    pub(super) fn styled_mesh(&mut self, id: NodeId, m: &GradientMesh) -> Option<StyledMesh> {
        let Some(record) = self.mesh_art(id, m)?.record else {
            self.warn_of_limit();
            return None;
        };
        let spare = self.mesh_link_spare.max(record.link_spare);
        let total = record.link_bytes.saturating_mul(2).saturating_add(self.mesh_link_bytes).saturating_add(spare);
        if record.link_bytes > 0 && total > MAX_MESH_LINK_BYTES {
            return None;
        }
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
        self.charge_links(&mesh.record);
        self.set_object_xy(xy.object());
        self.body.push_str(&mesh.record.text);
        true
    }

    /// End the clipping group of the mesh just written ([`Self::write_mesh`]), when it is in one: the
    /// region it is cut to, opaque, as its clipping path. The art after it is cut again.
    #[inline(never)]
    pub(super) fn end_mesh_cut(&mut self, cut: Option<Box<MeshCut>>) {
        let Some(cut) = cut else { return };
        let MeshCut { region, clip, at_q } = *cut;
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
/// included, by id, in each place one is written ([`Writer::art_place`]).
pub(in crate::ai_editing) fn own_meshes(doc: &Document) -> HashMap<NodeId, [usize; 2 * PLACES]> {
    let mut own: HashMap<NodeId, [usize; 2 * PLACES]> = HashMap::new();
    let roots = doc.layers.iter().map(|n| (n, 0)).chain(doc.symbols.iter().map(|s| (&s.art, PLACES)));
    for (n, place) in roots {
        walk_with_mask_uses([&**n], &mut |n, uses| {
            if matches!(n.kind, NodeKind::Mesh(_)) {
                let places = own.entry(n.id).or_default().iter_mut().skip(place).take(PLACES);
                places.for_each(|left| *left = left.saturating_add(uses));
            }
        });
    }
    own
}

/// A mesh to be written with an art style ([`Writer::styled_mesh`]).
pub(super) struct StyledMesh {
    id: NodeId,
    patches: usize,
    record: MeshRecord,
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
    /// `None` when there is no room for it, or when it reaches none of its region.
    record: Option<MeshRecord>,
}

/// A mesh as its lines ([`Writer::mesh_record`]).
struct MeshRecord {
    text: String,
    /// A point loses its link to a global swatch.
    lost_links: bool,
    /// The bytes of swatch names the reader keeps after stitching the mesh.
    link_bytes: usize,
    /// The excess of the per-patch swatch name bound over the kept bytes.
    link_spare: usize,
}

/// The swatch name bound while reading the patches of `m`, the name bytes kept at the stitched
/// points, and the named color space bytes written. The reader counts the longest name of a patch's
/// corners at each of its four points, then keeps one name per linked point in the stitched mesh.
/// The record writes a color space where it changes from one corner to the next.
fn ink_bytes(m: &GradientMesh, inks: &[Option<&MeshInk>]) -> (usize, usize, usize) {
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    let kept = inks.iter().flatten().map(|ink| ink.name.len()).fold(0usize, usize::saturating_add);
    let (mut need, mut spaces) = (0usize, 0usize);
    let mut space = None;
    for r in 0..rows {
        for c in 0..cols {
            let corners = [(r, c), (r + 1, c), (r + 1, c + 1), (r, c + 1)].map(|(r, c)| inks.get(r * (cols + 1) + c).copied().flatten());
            let longest = corners.iter().flatten().map(|ink| ink.name.len()).max().unwrap_or_default();
            need = need.saturating_add(longest.saturating_mul(4));
            for ink in corners {
                let written = ink.map(|ink| ink.space.as_str());
                if written != space {
                    spaces = spaces.saturating_add(written.map_or(0, str::len));
                    space = written;
                }
            }
        }
    }
    (need, kept, spaces)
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

/// A corner of a patch, the point `p` in the ink `ink` or in its own color: its color space when it
/// changes (in `space`), then `[color… opacity x y nx ny 1 px py 1] /N X#` (the opacity only
/// `with_opacity`) with its handles `next` and `prev`, `to_art` taking the document to the space the
/// corners are written in.
fn corner<'a>(
    s: &mut String,
    space: &mut &'a str,
    to_art: Affine,
    (p, ink): (&MeshPoint, Option<&'a MeshInk>),
    (next, prev): (usize, usize),
    with_opacity: bool,
) -> Option<()> {
    let (sp, values): (&'a str, Vec<f32>) = match (ink, p.color) {
        (Some(ink), _) => (ink.space.as_str(), vec![unit(p.tint)]),
        // The format's gray is lightness.
        (None, Color::Gray { k }) => ("/DeviceGray", vec![1.0 - unit(k)]),
        // The reader reads no Lab mesh colors: a Lab color is written in the working RGB space, as a
        // Lab fill is.
        (None, color @ (Color::Rgb { .. } | Color::Lab { .. })) => ("/DeviceRGB", ai_ops::rgb_values(color).to_vec()),
        (None, Color::Cmyk { c, m, y, k }) => ("/DeviceCMYK", vec![unit(c), unit(m), unit(y), unit(k)]),
    };
    if *space != sp {
        let _ = writeln!(s, "%_{sp} /CS X#");
        *space = sp;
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
/// nothing), each color as written ([`same_color`]), the same swatch, and each tint and opacity
/// within [`SETTLE_COLOR`].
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
        let linked = a.swatch == b.swatch && (a.tint - b.tint).abs() <= SETTLE_COLOR;
        near(a.p, b.p) && handles && linked && same_color(&a.color, &b.color) && (a.opacity - unit(b.opacity)).abs() <= SETTLE_COLOR
    })
}

/// Whether `read`, whose points are `m`'s as written in color mode `mode` ([`same_mesh`]), those
/// with an ink in `inks` in it, shows the colors of `m`'s patches between their points, as `mode` has
/// them ([`ai_ops::in_mode`]), within [`SETTLE_SHOWN`] a channel at every eighth of the way along and
/// across each patch. No patch mixes two spot inks: its points take one ink each, and the colors
/// between them would be process colors. A point at a tint of 0 paints no ink, so one spot ink beside
/// another at 0 counts as one ink: the canvas shows process colors between them, and the mesh as
/// written shows the same. One whose points are all in one ink, or white, mixes its
/// tints as written. Of the others, three kinds can mix otherwise. In one with a linked point that is
/// written without its swatch, points linked to one swatch, and white ones beside them, mix in the
/// swatch's color model, and as written they mix in their own: a dark, saturated Lab swatch beside a
/// light tint of it mixes to other colors in RGB. In one with an ink written in another color model
/// than its swatch's, the ink's tints mix in that model with the other colors. In a CMYK document,
/// one with an RGB or Lab point mixes in RGB, and as written in CMYK; where its corners have no
/// swatches and show colors within [`CLOSE_CORNERS`] a channel, the two mixes show nearly the same,
/// and it isn't looked at, as each color in between takes a separation of its own. One that also has
/// a CMYK point is always looked at: black in C, M and Y shows as black ink does, and halfway they mix
/// to a gray.
fn same_between(read: &GradientMesh, m: &GradientMesh, inks: &[Option<&MeshInk>], mode: ColorMode) -> bool {
    let (rows, cols) = (m.rows as usize, m.cols as usize);
    (0..rows).all(|r| {
        (0..cols).all(|c| {
            let at = [(r, c), (r, c + 1), (r + 1, c), (r + 1, c + 1)].map(|(r, c)| r * (cols + 1) + c);
            let corners = at.map(|i| m.points.get(i));
            let inks = at.map(|i| inks.get(i).copied().flatten());
            let any = |is: fn(&MeshPoint) -> bool| corners.iter().any(|p| p.is_some_and(is));
            if let Some(ink) = inks.iter().flatten().next() {
                let white = |i: usize| m.points.get(i).zip(read.points.get(i)).is_some_and(|(p, q)| paper(p) && paper(q));
                if at.iter().zip(&inks).all(|(i, k)| k.map_or_else(|| white(*i), |k| k.name == ink.name)) {
                    return true;
                }
            }
            let mut spots = corners.iter().zip(&inks).filter_map(|(p, k)| k.filter(|k| k.spot && p.is_some_and(|p| unit(p.tint) > 0.0)));
            if let Some(first) = spots.next()
                && spots.any(|k| k.name != first.name)
            {
                return false;
            }
            let one_color = corners.windows(2).all(|w| w[0].map(|p| p.color) == w[1].map(|p| p.color));
            let read_one_color = || {
                let first = read.points.get(at[0]);
                at[1..].iter().all(|&i| first.zip(read.points.get(i)).is_some_and(|(a, b)| same_color(&a.color, &b.color)))
            };
            let unlinked = corners.iter().zip(&inks).any(|(p, k)| k.is_none() && p.is_some_and(|p| p.swatch.is_some()));
            let linked = unlinked || inks.iter().flatten().any(|k| k.full.model() != k.own.model() || k.rgb.is_some());
            let lab = any(|p| matches!(p.color, Color::Lab { .. }));
            let converted = mode == ColorMode::Cmyk && (lab || any(|p| matches!(p.color, Color::Rgb { .. })));
            if !(converted || linked) || (one_color && read_one_color()) {
                return true;
            }
            if !linked && !any(|p| matches!(p.color, Color::Cmyk { .. })) {
                let shown = corners.map(|p| p.map_or([0.0; 3], |p| p.color.to_rgb()));
                let spread = |i: usize| shown.iter().map(|c| c[i]).fold(0.0, f32::max) - shown.iter().map(|c| c[i]).fold(1.0, f32::min);
                if (0..3).all(|i| spread(i) <= CLOSE_CORNERS) {
                    return true;
                }
            }
            (0..81u8).all(|i| {
                let (u, v) = (f64::from(i % 9) / 8.0, f64::from(i / 9) / 8.0);
                // A color linked to a swatch is a tint of the ink as written.
                let want = match m.paint_at(r, c, u, v).0 {
                    Paint::Solid { color, swatch, tint } => {
                        let of = |p: &Option<&MeshPoint>| p.is_some_and(|p| swatch.is_some() && p.swatch == swatch);
                        let ink = corners.iter().zip(inks).find_map(|(p, ink)| ink.filter(|_| of(p)));
                        ink.map_or_else(|| ai_ops::in_mode(color, mode), |ink| ink.full.tinted(tint))
                    }
                    _ => return false,
                };
                shows_alike(read.color_at(r, c, u, v).0, want)
            })
        })
    })
}

/// Whether `p` has no swatch and is white, as paper is: beside points of one swatch it is a tint of 0.
fn paper(p: &MeshPoint) -> bool {
    p.swatch.is_none() && is_white(&Paint::solid(p.color))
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

    /// A mesh in an opacity mask counts for each object that has the mask, in the places where the layers' or the
    /// symbols' art is written.
    #[test]
    fn meshes_in_shared_masks_count_for_each_use() {
        use std::sync::Arc;
        use vectorcraft_doc::Symbol;
        use vectorcraft_doc::shared_mask_art::rows;

        let points = (0..4).map(|i| MeshPoint::new(Point::new(f64::from(i % 2), f64::from(i / 2)), Color::BLACK, 1.0, [Vec2::ZERO; 4])).collect();
        let mut ids = Document::new(1.0, 1.0);
        let mesh = Node::new(ids.alloc_id(), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points }));
        for row in rows(&mut ids, &mesh) {
            let uses = row.copies << row.shared;
            let art = Arc::new(row.art);
            let mut doc = Document::new(1.0, 1.0);
            doc.layers = vec![art.clone()];
            assert_eq!(own_meshes(&doc), HashMap::from([(mesh.id, [[uses; PLACES], [0; PLACES]].concat().try_into().unwrap())]), "{}", row.name);
            doc.symbols.push(Symbol { name: "Meshes".into(), art, dynamic: false });
            assert_eq!(own_meshes(&doc), HashMap::from([(mesh.id, [uses; 2 * PLACES])]), "{}, in a symbol too", row.name);
        }
    }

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
