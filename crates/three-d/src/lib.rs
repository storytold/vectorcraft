//! Portable 3D effect geometry: Revolve, Extrude & Bevel, Inflate and Rotate. No windowing, GPU or
//! document dependencies.
//!
//! Open profiles optionally close their circular ends with caps, and a partial sweep its cut sides. Faces are projected and sorted back to front,
//! then flat or smoothly shaded with vector gradients. This preview uses a painter's algorithm, not a depth buffer:
//! intersecting profiles can have ambiguous visibility and are not solid modelling inputs.
//!
//! [`fold`] finds the panels and hinges of a flat packaging blank from its fold lines.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod fold;
mod solid;
mod visibility;
pub use solid::{
    Bevel, BevelProfile, BevelShape, DepthPlane, Extrude, FaceMap, Facet, FacetCut, Inflate, MapCell, MeshFace, PlanarFace, SolidSurface,
    SurfaceKind, TOO_COMPLEX_SOLID, View, extrude, extrude_face_map, extrude_mesh_art, extrude_mesh_face, extrude_side_size, extrude_surfaces,
    inflate, inflate_each, inflate_mesh_art, inflate_together, plane, plane_face_map, plane_lines, plane_mesh_art, plane_mesh_face, revolve_face_map,
    revolve_mesh_art, revolve_mesh_face,
};
pub use visibility::{VisibleFace, visible_faces};
mod work;
pub use work::{
    geometry_work, segment_boxes, spend_boolean_work, spend_face_work, spend_geometry_work, spend_overlap_work, spend_union_work,
    whole_geometry_work, within_geometry_work,
};
mod shading;
pub use shading::{ClassicShading, ClassicSurface, LightGradient, RgbGradient, ShadeGradient};
mod lights;
pub use lights::{Light, Lights, MAX_LIGHTS};
mod environment;
pub use environment::{Environment, EnvironmentLevel, EnvironmentSource};
mod material;
pub use material::{Highlight, Material};
mod caps;
mod mesh;
pub use mesh::{
    Mesh, MeshPart, MeshProjection, MeshedSolid, NumberedMesh, SurfaceMesh, extrude_mesh, extrude_meshed, inflate_meshed, inflate_meshes, plane_mesh,
    plane_meshed, revolve_mesh, revolve_mesh_numbered, revolve_mesh_projection, revolve_mesh_surface,
};
mod runs;
pub use runs::{revolve_split, revolve_surfaces};
mod shadow;
pub use shadow::{
    MAX_SHADOW_FACES, Shadow, ShadowCaster, ShadowPlane, ShadowPosition, SolidFaces, TOO_COMPLEX_SHADOW, extrude_shadowed, inflate_shadowed,
    plane_shadowed, revolve_facets_shadowed, revolve_shadowed,
};

use craft_geom::kurbo::{ParamCurveArclen, ParamCurveDeriv};
use craft_geom::{BezPath, FillRule, ParamCurve, PathData, Point, Rect, Shape, Vec2};
use work::{FACE, POINT, charge, charge_union};

/// Resource limits shared by desktop, CLI and browser evaluation.
const MAX_PROFILE_POINTS: usize = 16_384;
const MAX_FACES: usize = 32768;
/// Most faces Revolve builds for one object, its members together: about 460 MB of drawn art.
const MAX_REVOLVE_FACES: usize = 163_840;
/// Most faces Extrude & Bevel and Inflate build for one solid, as many as Revolve's.
const MAX_SOLID_FACES: usize = MAX_REVOLVE_FACES;
/// Most faces the Extrude & Bevel or Inflate solids of one effect on one object keep together: the
/// solid of its fill and those of its strokes, a group's members' all counted, as many as one solid's.
pub const MAX_OBJECT_FACES: usize = MAX_SOLID_FACES;
/// Samples a curved profile segment takes, and the fewest it takes on a surface over its budget.
const CURVE_SAMPLES: usize = 16;
const MIN_CURVE_SAMPLES: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct V3(f64, f64, f64);

impl V3 {
    fn sub(self, b: Self) -> Self {
        Self(self.0 - b.0, self.1 - b.1, self.2 - b.2)
    }
    fn cross(self, b: Self) -> Self {
        Self(self.1 * b.2 - self.2 * b.1, self.2 * b.0 - self.0 * b.2, self.0 * b.1 - self.1 * b.0)
    }
    fn dot(self, b: Self) -> f64 {
        self.0 * b.0 + self.1 * b.1 + self.2 * b.2
    }
    fn unit(self) -> Self {
        let l = self.dot(self).sqrt();
        if l < 1e-12 { Self::default() } else { Self(self.0 / l, self.1 / l, self.2 / l) }
    }
}

/// The vertical axis is offset outward from the selected edge of the profile's bounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Left,
    Right,
}

/// All angles are degrees; offset is in document points, lighting values are 0..1 (ambient 0..2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Revolve {
    pub angle: f64,
    pub offset: f64,
    pub edge: Edge,
    pub rotation_x: f64,
    pub rotation_y: f64,
    pub rotation_z: f64,
    /// Perspective, 0° (none) to 160°: see [`eye_distance`].
    pub perspective: f64,
    /// Radial subdivisions for a full turn, clamped to 8..128.
    pub segments: usize,
    /// The light's Rotation, −180° to 180°: round the object on the page, 0° on its right and
    /// counterclockwise.
    pub light_rotation: f64,
    /// The light's Height, 0° to 90°: from beside the object (0°) to straight in front of it.
    pub light_height: f64,
    /// The light is behind the object (Move light to the back of object) rather than in front.
    pub light_behind: bool,
    /// Opaque RGB light color, each channel 0..1. Ambient light stays neutral.
    pub light_color: [f64; 3],
    pub light_intensity: f64,
    /// Softness, 0 (a sharp fall-off) to 1: how far round the object the light reaches.
    pub light_softness: f64,
    /// Explicit light list. None retains the earlier single-light parameters exactly.
    pub lights: Option<Lights>,
    /// Ambient Light, 0 to 2.
    pub ambient: f64,
    pub shade: bool,
    /// The surface's Roughness and Metallic. [`Material::DEFAULT`] shades as before they existed;
    /// any other material adds its specular light ([`Highlight`]).
    pub material: Material,
    /// The surroundings the surface reflects, scaled by [`Revolve::ambient`]. With
    /// [`Environment::DEFAULT`] a surface of [`Material::DEFAULT`] reflects nothing; any other
    /// environment is reflected by every material.
    pub environment: Environment,
    /// Interpolate profile normals using vector gradients. Enabled by default.
    pub smooth_shading: bool,
    /// Close circular endpoint rings of open profiles (sectors on a partial sweep), and the two
    /// angular cut sides of a partial sweep: each is one flat face of the region between an open
    /// profile and the axis, and of a closed profile's own area with its holes left open. Off, the
    /// surface is hollow. Enabled by default.
    pub cap_ends: bool,
    /// The profile's fill rule, which decides the holes the cut sides leave open in [`revolve`] and
    /// [`revolve_shadowed`]. Nonzero by default.
    pub fill_rule: FillRule,
    /// Samples for each curved profile segment, from [`revolve_curve_samples`] for the surfaces of
    /// one object. `None` plans them from the profile alone.
    pub curve_samples: Option<usize>,
    /// Graphics are mapped onto the side: its faces carry a [`SurfaceCell`], and a closed profile
    /// that does not touch the axis takes an anchor where its side is cut. Off by default, which
    /// leaves the faces as they are without graphics.
    pub map_surface: bool,
    /// Graphics are mapped onto the runs of the profile between corner anchors, each its own
    /// surface, and onto the two cut faces of a partial sweep ([`revolve_surfaces`]): the side's
    /// faces carry a [`SurfaceCell`] on their run and the cut faces name their end. Takes the place
    /// of [`Revolve::map_surface`]. Off by default.
    pub map_runs: bool,
}

/// The default light's Rotation and Height: the light of the earlier default direction (45° to the
/// left of the eye and 45° up), to the left of and above the object, 30° in front of it.
pub const DEFAULT_LIGHT: (f64, f64) = (125.264_389_682_754_65, 30.0);

impl Default for Revolve {
    fn default() -> Self {
        Self {
            angle: 360.0,
            offset: 0.0,
            edge: Edge::Left,
            rotation_x: 0.0,
            rotation_y: 0.0,
            rotation_z: 0.0,
            perspective: 0.0,
            segments: 64,
            light_rotation: DEFAULT_LIGHT.0,
            light_height: DEFAULT_LIGHT.1,
            light_behind: false,
            light_color: [1.0; 3],
            light_intensity: 0.8,
            light_softness: 0.0,
            lights: None,
            ambient: 0.25,
            shade: true,
            material: Material::DEFAULT,
            environment: Environment::DEFAULT,
            smooth_shading: true,
            cap_ends: true,
            fill_rule: FillRule::NonZero,
            curve_samples: None,
            map_surface: false,
            map_runs: false,
        }
    }
}

/// The widest documented Perspective.
pub const MAX_PERSPECTIVE: f64 = 160.0;

/// How far the eye is from the centre of an object of half size `size`, for a Perspective of
/// `angle` degrees: from where a sphere of √3 × `size` about the centre (the box around the object
/// fits inside it) fills that angle of the view. 0° is no perspective (`None`, the eye infinitely
/// far); at 160° the eye is just outside the sphere, so never inside the object.
fn eye_distance(angle: f64, size: f64) -> Option<f64> {
    let angle = finite(angle, 0.0, 0.0, MAX_PERSPECTIVE);
    (angle > 0.0).then(|| 3f64.sqrt() * size / (angle / 2.0).to_radians().sin())
}

/// The scale of a view-space point `z` in front of the object's centre plane, for an eye at
/// `eye`: 1 without perspective. Parts reaching past the eye's sphere (a wide outward bevel at a
/// wide angle) are held just in front of the eye rather than turned inside out.
fn perspective_scale(eye: Option<f64>, z: f64) -> f64 {
    eye.map_or(1.0, |e| e / (e - z).max(e * 1e-3))
}

/// The Perspective angle that shows exactly what the earlier 0–1 perspective strength did (files
/// from before the angle). The strength put the eye at 4 × the object's half size / strength, so
/// sin(angle / 2) = √3 × strength / 4: full strength is about 51°.
pub fn perspective_from_strength(strength: f64) -> f64 {
    let s = finite(strength, 0.0, 0.0, 1.0);
    2.0 * (3f64.sqrt() * s / 4.0).asin().to_degrees()
}

/// The Rotation, Height and side of the light an earlier effect set by its azimuth (degrees round
/// the vertical axis, 0° at the eye) and elevation (degrees up): the same direction, so it lights
/// the object exactly as before.
pub fn light_from_azimuth_elevation(azimuth: f64, elevation: f64) -> (f64, f64, bool) {
    let (azimuth, elevation) = (finite(azimuth, -45.0, -360.0, 360.0), finite(elevation, 45.0, -90.0, 90.0));
    let (sl, cl) = elevation.to_radians().sin_cos();
    let (sa, ca) = azimuth.to_radians().sin_cos();
    let [x, y, z] = [cl * sa, -sl, cl * ca];
    // Straight in front or behind, any Rotation is the same light.
    let rotation = if x.hypot(y) < 1e-12 { 0.0 } else { (-y).atan2(x).to_degrees() + 0.0 };
    (rotation, z.abs().min(1.0).asin().to_degrees(), z < 0.0)
}

/// How bright a face with unit normal `n` is under the light `l` (both in view space): the ambient
/// light plus the light's intensity where it reaches. Without softness the light falls off with
/// the cosine to nothing at 90°; softness wraps it further round the object, at 100 % to nothing
/// only straight away from it. Never brighter than the art's own colour.
fn brightness(o: &Revolve, n: V3, l: V3) -> f64 {
    if !o.shade {
        return 1.0;
    }
    if o.lights.is_some() {
        let rgb = illumination(o, n, l);
        return (rgb[0] + rgb[1] + rgb[2]) / 3.0;
    }
    let s = o.light_softness;
    let lit = ((n.dot(l) + s) / (1.0 + s)).max(0.0);
    (o.ambient + o.light_intensity * lit).clamp(0.0, 1.0)
}

fn direct_light(o: &Revolve, n: V3, l: V3) -> f64 {
    o.light_intensity * ((n.dot(l) + o.light_softness) / (1.0 + o.light_softness)).max(0.0)
}

fn illumination(o: &Revolve, n: V3, l: V3) -> [f64; 3] {
    if !o.shade {
        return [1.0; 3];
    }
    if o.lights.is_some() {
        return unclipped_illumination(o, n, l).map(|v| v.clamp(0.0, 1.0));
    }
    let direct = direct_light(o, n, l);
    o.light_color.map(|c| (o.ambient + direct * c).clamp(0.0, 1.0))
}

fn unclipped_illumination(o: &Revolve, n: V3, legacy_light: V3) -> [f64; 3] {
    let mut rgb = [o.ambient; 3];
    if let Some(lights) = o.lights {
        for light in lights.iter() {
            let direct = light.direct(n);
            for (out, color) in rgb.iter_mut().zip(light.color) {
                *out += direct * color;
            }
        }
    } else {
        let direct = direct_light(o, n, legacy_light);
        for (out, color) in rgb.iter_mut().zip(o.light_color) {
            *out += direct * color;
        }
    }
    rgb
}

fn finite(v: f64, fallback: f64, min: f64, max: f64) -> f64 {
    if v.is_finite() { v.clamp(min, max) } else { fallback }
}

impl Revolve {
    /// Unit bases of the rings that adjust the Euler X, Y and Z view parameters.
    /// X turns before Y and Z, Y before Z, and Z turns in the screen plane.
    /// Each pair has a cross product pointing along that parameter's rotation axis.
    pub fn rotation_planes(self) -> [[[f64; 3]; 2]; 3] {
        let o = self.sanitized();
        let x_frame = Self { rotation_x: 0.0, ..o };
        let y_frame = Self { rotation_x: 0.0, rotation_y: 0.0, ..o };
        [
            [x_frame.rotate(V3(0.0, 1.0, 0.0)), x_frame.rotate(V3(0.0, 0.0, 1.0))],
            [y_frame.rotate(V3(1.0, 0.0, 0.0)), y_frame.rotate(V3(0.0, 0.0, -1.0))],
            [V3(1.0, 0.0, 0.0), V3(0.0, 1.0, 0.0)],
        ]
        .map(|plane| plane.map(|v| [v.0, v.1, v.2]))
    }

    /// The fixed centre of view rotation, in document coordinates.
    pub fn rotation_origin(self, bounds: Rect) -> Point {
        let o = self.sanitized();
        Point::new(if o.edge == Edge::Left { bounds.x0 - o.offset } else { bounds.x1 + o.offset }, bounds.center().y)
    }

    /// Rotated unit axes for a view-orientation guide (screen Y points down).
    pub fn view_axes(self) -> [Point; 3] {
        [V3(1.0, 0.0, 0.0), V3(0.0, 1.0, 0.0), V3(0.0, 0.0, 1.0)].map(|v| {
            let p = self.sanitized().rotate(v);
            Point::new(p.0, p.1)
        })
    }

    /// The same projected vertical axis used by the surface evaluator.
    pub fn projected_axis(self, bounds: Rect) -> [Point; 2] {
        let o = self.sanitized();
        let axis = match o.edge {
            Edge::Left => bounds.x0 - o.offset,
            Edge::Right => bounds.x1 + o.offset,
        };
        let center_y = bounds.center().y;
        let radius = (bounds.x0 - axis).abs().max((bounds.x1 - axis).abs());
        let eye = eye_distance(o.perspective, radius.max(bounds.height().abs()).max(1.0));
        [bounds.y0, bounds.y1].map(|y| {
            let v = o.rotate(V3(0.0, y - center_y, 0.0));
            let factor = perspective_scale(eye, v.2);
            Point::new(axis + v.0 * factor, center_y + v.1 * factor)
        })
    }

    /// Directional light in view space, shared by shading and interactive guides.
    pub fn light_direction(self) -> [f64; 3] {
        let o = self.sanitized();
        let (sr, cr) = o.light_rotation.to_radians().sin_cos();
        let (sh, ch) = o.light_height.to_radians().sin_cos();
        [ch * cr, -ch * sr, if o.light_behind { -sh } else { sh }]
    }

    /// The directional lights the surface is shaded with: its [`Revolve::lights`], or the one light
    /// its single-light settings describe.
    pub fn active_lights(self) -> Vec<Light> {
        let o = self.sanitized();
        match o.lights {
            Some(lights) => lights.iter().copied().collect(),
            None => vec![Light {
                rotation: o.light_rotation,
                height: o.light_height,
                behind: o.light_behind,
                color: o.light_color,
                intensity: o.light_intensity,
                softness: o.light_softness,
            }],
        }
    }

    /// Whether the surface shades with its material and environment, which needs RGB shading for its
    /// highlight ([`Highlight`]) and a metal's tint: Shading is on, and the material is not
    /// [`Material::DEFAULT`] or an environment other than [`Environment::DEFAULT`] gives light.
    pub fn shades_material(&self) -> bool {
        material::shades(self)
    }

    /// Light-direction orbits as (centre, cosine basis, sine basis), in view space.
    /// The first changes the Rotation at the current Height: a circle on the page. The second
    /// changes the Height at the current Rotation; its parameter runs 0..90 degrees.
    pub fn light_orbits(self) -> [[[f64; 3]; 3]; 2] {
        let o = self.sanitized();
        let (sr, cr) = o.light_rotation.to_radians().sin_cos();
        let (sh, ch) = o.light_height.to_radians().sin_cos();
        let side = if o.light_behind { -1.0 } else { 1.0 };
        [[[0.0, 0.0, side * sh], [ch, 0.0, 0.0], [0.0, -ch, 0.0]], [[0.0, 0.0, 0.0], [cr, -sr, 0.0], [0.0, 0.0, side]]]
    }

    /// The Rotation and Height of a light dragged to `point` on the page (in units of the light
    /// guide's radius, y down), on the side it is already on: the further out, the lower. At the
    /// centre the Rotation is kept.
    pub fn light_at_on_side(self, point: Point) -> [f64; 2] {
        let o = self.sanitized();
        let point = Point::new(finite(point.x, 0.0, -1e8, 1e8), finite(point.y, 0.0, -1e8, 1e8));
        let r = point.x.hypot(point.y);
        let rotation = if r < 1e-9 { o.light_rotation } else { (-point.y).atan2(point.x).to_degrees() };
        [rotation, r.min(1.0).acos().to_degrees()]
    }

    fn sanitized(self) -> Self {
        Self {
            angle: finite(self.angle, 360.0, 0.0, 360.0),
            offset: finite(self.offset, 0.0, 0.0, 1e5),
            rotation_x: finite(self.rotation_x, 0.0, -360.0, 360.0),
            rotation_y: finite(self.rotation_y, 0.0, -360.0, 360.0),
            rotation_z: finite(self.rotation_z, 0.0, -360.0, 360.0),
            perspective: finite(self.perspective, 0.0, 0.0, MAX_PERSPECTIVE),
            segments: self.segments.clamp(8, 128),
            light_rotation: (finite(self.light_rotation, DEFAULT_LIGHT.0, -1e6, 1e6) + 180.0).rem_euclid(360.0) - 180.0,
            light_height: finite(self.light_height, DEFAULT_LIGHT.1, 0.0, 90.0),
            light_intensity: finite(self.light_intensity, 0.8, 0.0, 1.0),
            light_softness: finite(self.light_softness, 0.0, 0.0, 1.0),
            light_color: self.light_color.map(|c| finite(c, 1.0, 0.0, 1.0)),
            ambient: finite(self.ambient, 0.25, 0.0, 2.0),
            ..self
        }
    }
    /// How many steps a sanitized sweep takes.
    fn steps(self) -> usize {
        ((self.segments as f64 * self.angle / 360.0).ceil() as usize).max(1)
    }

    fn rotate(self, v: V3) -> V3 {
        let (sx, cx) = self.rotation_x.to_radians().sin_cos();
        let (sy, cy) = self.rotation_y.to_radians().sin_cos();
        let (sz, cz) = self.rotation_z.to_radians().sin_cos();
        let v = V3(v.0, cx * v.1 - sx * v.2, sx * v.1 + cx * v.2);
        let v = V3(cy * v.0 + sy * v.2, v.1, -sy * v.0 + cy * v.2);
        V3(cz * v.0 - sz * v.1, sz * v.0 + cz * v.1, v.2)
    }
}

/// One projected vector face. Brightness multiplies the source colour; an optional
/// gradient replaces that constant brightness for a smoothly shaded triangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub points: Vec<Point>,
    pub depth: f64,
    /// The face's unit normal in view space (x right, y down, z toward the viewer), turned to the
    /// side the viewer sees.
    pub normal: [f64; 3],
    pub brightness: f64,
    pub gradient: Option<ShadeGradient>,
    /// RGB illumination and its unclipped smooth ramp, independent of the legacy white ramp.
    pub illumination: [f64; 3],
    pub light_gradient: Option<LightGradient>,
    pub rgb_gradient: Option<RgbGradient>,
    /// The light a material other than [`Material::DEFAULT`] reflects over the paint; `None` for
    /// the default material and when the face is not shaded.
    pub highlight: Option<Highlight>,
    /// Curved vector boundary; points remain a bounded visibility approximation.
    pub outline: Option<PathData>,
    /// A single endpoint disk or sector, with its axis centre first in points.
    pub cap: bool,
    /// Bounded radial strips for a body face joining two curved endpoint rings.
    pub visibility_pieces: Option<Vec<Vec<Point>>>,
    /// For a face of the swept side (not an end cap): where its corners lie on the side surface,
    /// for a graphic mapped onto it.
    pub surface: Option<SurfaceCell>,
    /// For a cut face of a partial sweep with [`Revolve::map_runs`], which one it is: the front
    /// shows the profile as it lies on the page, and the back shows it mirrored.
    pub end: Option<PlanarFace>,
    /// The face's plane in view space and the projection it was drawn with, for its depth at a
    /// point of the drawing ([`DepthPlane::depth_at`]). `None` when its corners lie more than
    /// 0.001 pt off one plane or a corner is at or past the eye.
    pub plane: Option<DepthPlane>,
}

/// Where a face of a side surface lies on it unrolled flat, for the graphics mapped onto it. On
/// Extrude & Bevel's side ([`Facet::surface`]) x runs along the outline and y from the front toward
/// the back. On Revolve's swept side x runs around the
/// axis and y along the profile, in points. x is the angle from the middle of the surface times the
/// point's own distance from the axis, so a graphic keeps its size at every distance and wraps
/// farther around the axis where the profile comes closer to it. y is the length along the profile
/// from its middle, increasing toward the profile's lower end; on a closed contour that does not
/// touch the axis the middle is where its outer side crosses the middle height of its bounds. The
/// middle of the surface around the axis is the side that faces the viewer before the rotation
/// ([`surface_middle`]). Only the faces of the longest contour of a compound profile carry a cell.
/// With [`Revolve::map_runs`] every contour's faces do, each on its own run of the profile laid out
/// from its top left corner ([`revolve_surfaces`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceCell {
    /// The surface the face lies on, counted from 0: always 0 but on Revolve's side with
    /// [`Revolve::map_runs`].
    pub surface: usize,
    /// The corners of the face on the page: its `points` before an edge along an end cap's ring
    /// is curved.
    pub page: Vec<Point>,
    /// The surface point of each of `page`, in the same order.
    pub uv: Vec<Point>,
    /// The face shows the outside of the surface (the side away from the axis, or out of the
    /// region a closed profile encloses) to the viewer.
    pub outward: bool,
}

/// The size of Revolve's side surface unrolled ([`SurfaceCell`]), which is the side of the
/// profile's longest contour: its width around the axis at that contour's largest distance from it
/// over the part of the sweep a viewer can see from the front ([`surface_span`]: half a turn at
/// most), and the contour's length. `None` when the profile has no length or lies on the axis.
pub fn revolve_surface_size(path: &PathData, bounds: Rect, options: Revolve) -> Option<(f64, f64)> {
    let o = options.sanitized();
    let axis = revolve_projection(bounds, o).origin.x;
    let sp = path.subpaths.get(longest_contour(path, axis)?)?;
    let length = swept_length(sp, axis);
    let segments = if sp.closed { sp.anchors.len() } else { sp.anchors.len().saturating_sub(1) };
    let radius = (0..segments).map(|i| sp.segment(i).bounding_box()).fold(0.0f64, |r, b| r.max((b.x0 - axis).abs()).max((b.x1 - axis).abs()));
    let width = surface_span(o.angle.to_radians(), o.edge) * radius;
    (width.is_finite() && length.is_finite() && width > 0.0 && length > 0.0).then_some((width, length))
}

/// The length of contour `sp` that sweeps a surface about `axis`: every segment but those that lie
/// wholly on the axis.
fn swept_length(sp: &craft_geom::SubPath, axis: f64) -> f64 {
    let segments = if sp.closed { sp.anchors.len() } else { sp.anchors.len().saturating_sub(1) };
    (0..segments)
        .map(|i| {
            // A segment sweeps nothing only when the whole of it lies on the axis: its control
            // points as well as its ends.
            let c = sp.segment(i);
            let on_axis = [c.p0, c.p1, c.p2, c.p3].iter().all(|p| (p.x - axis).abs() <= 1e-9);
            if on_axis { 0.0 } else { ParamCurveArclen::arclen(&c, 1e-3) }
        })
        .sum()
}

/// The contour of `path` with the longest [`swept_length`] about `axis` (the first of equal ones),
/// which carries Revolve's graphics. `None` when no contour sweeps a surface.
fn longest_contour(path: &PathData, axis: f64) -> Option<usize> {
    path.subpaths
        .iter()
        .map(|sp| swept_length(sp, axis))
        .enumerate()
        .filter(|(_, l)| l.is_finite() && *l > 0.0)
        .fold(None, |best: Option<(usize, f64)>, (k, l)| if best.is_some_and(|(_, top)| top >= l) { best } else { Some((k, l)) })
        .map(|(k, _)| k)
}

/// The angle of a Revolve sweep of `sweep` radians, about an axis on the profile's `edge`, at the
/// middle of its side surface ([`SurfaceCell`]). Before the rotation the viewer looks straight at
/// the angle 90° with the axis on the left and 270° with it on the right, and sees the half turn
/// around it. The middle is the middle of the part of the sweep in that half turn, or half the
/// sweep when no part is in it.
fn surface_middle(sweep: f64, edge: Edge) -> f64 {
    use std::f64::consts::{FRAC_PI_2, PI};
    match edge {
        Edge::Left => FRAC_PI_2.min(sweep / 2.0),
        Edge::Right if sweep > PI => (3.0 * FRAC_PI_2).min((PI + sweep) / 2.0),
        Edge::Right => sweep / 2.0,
    }
}

/// The angle of a Revolve sweep of `sweep` radians about an axis on `edge` that a viewer sees from
/// the front before the rotation, about [`surface_middle`]: the part of the sweep in the half turn
/// facing the viewer, or the whole sweep when no part is in it.
fn surface_span(sweep: f64, edge: Edge) -> f64 {
    use std::f64::consts::PI;
    match edge {
        Edge::Right if sweep > PI => (sweep - PI).min(PI),
        _ => sweep.min(PI),
    }
}

/// Where the four corners of the quad that the profile's edge from `a` to `b` sweeps in one step
/// about `axis` lie on the side surface ([`SurfaceCell`]), in the quad's order (`a`, `b`, then `b`
/// and `a` one step on): y is `along`, the surface y of each end of the edge, and x is the step's
/// surface angle at each end, `angle`, times the corner's own distance from the axis.
fn surface_corners(a: Point, b: Point, axis: f64, [va, vb]: [f64; 2], [t0, t1]: [f64; 2]) -> [Point; 4] {
    let (ra, rb) = ((a.x - axis).abs(), (b.x - axis).abs());
    [Point::new(t0 * ra, va), Point::new(t0 * rb, vb), Point::new(t1 * rb, vb), Point::new(t1 * ra, va)]
}

/// The surface y ([`SurfaceCell`]) of each end of each piece of a contour's profile `profile`
/// about `axis`: the length along the profile from its middle, counted from just after the
/// pieces that lie on the axis (which sweep no surface and add no length) on a closed contour.
fn along_profile(profile: &[Point], axis: f64, closed: bool) -> Vec<[f64; 2]> {
    let n = profile.len().saturating_sub(1);
    if n == 0 {
        return vec![];
    }
    let on_axis = |k: usize| match (profile.get(k), profile.get(k + 1)) {
        (Some(a), Some(b)) => (a.x - axis).abs() <= 1e-9 && (b.x - axis).abs() <= 1e-9,
        _ => true,
    };
    if closed
        && !(0..n).any(&on_axis)
        && let Some(out) = around_ring(profile, axis, n)
    {
        return out;
    }
    let start = if closed { (0..n).find(|&k| on_axis((k + n - 1) % n) && !on_axis(k)).unwrap_or(0) } else { 0 };
    let mut out = vec![[0.0; 2]; n];
    let mut length = 0.0;
    for step in 0..n {
        let k = (start + step) % n;
        let piece = if on_axis(k) { 0.0 } else { profile.get(k).zip(profile.get(k + 1)).map_or(0.0, |(a, b)| a.distance(*b)) };
        if let Some(slot) = out.get_mut(k) {
            *slot = [length, length + piece];
        }
        length += piece;
    }
    // y increases toward the profile's lower end on the page: the end of an open contour, or the
    // point half way along a closed one.
    let middle = length / 2.0;
    let first = profile.get(start).map_or(0.0, |p| p.y);
    let end = if closed {
        (0..n)
            .map(|step| (start + step) % n)
            .find_map(|k| {
                let [a, b] = *out.get(k)?;
                let (p, q) = (profile.get(k)?, profile.get(k + 1)?);
                (b >= middle).then_some(p.y + (q.y - p.y) * if b > a { (middle - a) / (b - a) } else { 0.0 })
            })
            .unwrap_or(first)
    } else {
        profile.last().map_or(first, |p| p.y)
    };
    let sign = if end >= first { 1.0 } else { -1.0 };
    out.into_iter().map(|[a, b]| [(a - middle) * sign, (b - middle) * sign]).collect()
}

/// [`along_profile`] of a closed contour `profile` of `n` pieces with none on `axis`: y is 0 where
/// the contour's outer side (its crossing farthest from the axis) crosses the middle height of its
/// bounds and increases from there in the direction that runs down the page. The contour is cut at
/// its anchor nearest half way around from there, on its far side. `None` when the contour has no
/// height or no length.
fn around_ring(profile: &[Point], axis: f64, n: usize) -> Option<Vec<[f64; 2]>> {
    let RingFrame { ends, length, at, sign } = ring_frame(profile, axis, n)?;
    // The cut is at the anchor nearest half way around from the crossing, so no piece runs across
    // it: the pieces run on from there, once around. [`ring_cut`] puts an anchor there.
    let opposite = at + length / 2.0;
    let round = |d: f64| {
        let d = d.rem_euclid(length);
        d.min(length - d)
    };
    let cut = ends
        .iter()
        .map(|[a, _]| *a)
        .fold(None, |best: Option<f64>, a| if best.is_some_and(|b| round(b - opposite) <= round(a - opposite)) { best } else { Some(a) })?;
    let first = (cut - at).rem_euclid(length) - length;
    Some(
        ends.into_iter()
            .map(|[a, b]| {
                let s = first + (a - cut).rem_euclid(length);
                [s * sign, (s + (b - a)) * sign]
            })
            .collect(),
    )
}

/// Where a closed contour `profile` with no piece on `axis` is cut for [`around_ring`]: the piece
/// that the point half way around from its outer crossing lies inside, and how far along it, when
/// that point is not an anchor already. `None` otherwise, or for a contour that [`around_ring`]
/// does not measure.
fn ring_cut(profile: &[Point], axis: f64) -> Option<(usize, f64)> {
    let n = profile.len().saturating_sub(1);
    let on_axis = |k: usize| match (profile.get(k), profile.get(k + 1)) {
        (Some(a), Some(b)) => (a.x - axis).abs() <= 1e-9 && (b.x - axis).abs() <= 1e-9,
        _ => true,
    };
    if n == 0 || (0..n).any(on_axis) {
        return None;
    }
    let RingFrame { ends, length, at, .. } = ring_frame(profile, axis, n)?;
    let opposite = (at + length / 2.0).rem_euclid(length);
    ends.iter().enumerate().find_map(|(k, [a, b])| {
        let t = if b > a { (opposite - a) / (b - a) } else { return None };
        (t > 1e-9 && t < 1.0 - 1e-9).then_some((k, t))
    })
}

/// The pieces of a closed contour, measured for [`around_ring`].
struct RingFrame {
    /// Each piece's length along the contour from its first anchor, at each end.
    ends: Vec<[f64; 2]>,
    /// The contour's length.
    length: f64,
    /// The length along the contour of its crossing farthest from the axis at the middle height
    /// of its bounds.
    at: f64,
    /// 1 when the contour runs down the page there, -1 when it runs up.
    sign: f64,
}

/// [`RingFrame`] of closed contour `profile` of `n` pieces about `axis`. `None` when the contour
/// has no height or no length.
fn ring_frame(profile: &[Point], axis: f64, n: usize) -> Option<RingFrame> {
    let (top, bottom) = profile.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(t, b), p| (t.min(p.y), b.max(p.y)));
    let mid = (top + bottom) / 2.0;
    let mut ends = Vec::with_capacity(n);
    let mut length = 0.0;
    // The crossing farthest from the axis: its distance from it, its length along the contour
    // and the direction down the page there.
    let mut crossing: Option<(f64, f64, f64)> = None;
    for k in 0..n {
        let (p, q) = (profile.get(k)?, profile.get(k + 1)?);
        let piece = p.distance(*q);
        if (p.y - mid) * (q.y - mid) <= 0.0 && p.y != q.y {
            let t = (mid - p.y) / (q.y - p.y);
            let distance = (p.x + (q.x - p.x) * t - axis).abs();
            if crossing.is_none_or(|(far, ..)| distance > far) {
                crossing = Some((distance, length + piece * t, if q.y > p.y { 1.0 } else { -1.0 }));
            }
        }
        ends.push([length, length + piece]);
        length += piece;
    }
    let (_, at, sign) = crossing?;
    (length.is_finite() && length > 0.0).then_some(RingFrame { ends, length, at, sign })
}

impl Face {
    pub fn path(&self) -> PathData {
        if let Some(path) = &self.outline {
            return path.clone();
        }
        let mut bp = BezPath::new();
        if let Some(first) = self.points.first() {
            bp.move_to(*first);
            for p in self.points.iter().skip(1) {
                bp.line_to(*p);
            }
            bp.close_path();
        }
        PathData::from_bezpath(&bp)
    }
}

/// Body faces and a cap's planar seed use identical two-sided shading and projection.
fn project_face(vertices: &[V3], normals: Option<&[V3]>, o: Revolve, origin: Point, eye: Option<f64>, light: V3) -> Result<Option<Face>, String> {
    let Some(first) = vertices.first() else { return Ok(None) };
    // A triangle fan also handles a quad whose first edge lies on the axis.
    let mut normal = vertices
        .get(1..)
        .unwrap_or_default()
        .windows(2)
        .filter_map(|pair| {
            let [a, b] = pair else { return None };
            Some(a.sub(*first).cross(b.sub(*first)).unit())
        })
        .find(|n| n.dot(*n) >= 0.5)
        .unwrap_or_default();
    if normal.dot(normal) < 0.5 {
        return Ok(None);
    }
    // Profiles may run up or down. Shade the visible side of this two-sided surface.
    if normal.2 < 0.0 {
        normal = V3(-normal.0, -normal.1, -normal.2);
    }
    let flat_brightness = brightness(&o, normal, light);
    // As for an extruded face: no plane when a corner lies off it, or when the projection holds a
    // corner just in front of the eye, so the drawing no longer matches the plane's projection.
    let centre = vertices.iter().fold(V3::default(), |s, v| V3(s.0 + v.0, s.1 + v.1, s.2 + v.2));
    let centre = V3(centre.0 / vertices.len() as f64, centre.1 / vertices.len() as f64, centre.2 / vertices.len() as f64);
    let offset = normal.dot(centre);
    let held = eye.is_some_and(|e| vertices.iter().any(|v| e - v.2 < e * 1e-3));
    let flat = !held && vertices.iter().all(|v| (normal.dot(*v) - offset).abs() <= 1e-3);
    let plane = flat.then_some(DepthPlane { normal: [normal.0, normal.1, normal.2], offset, center: origin, eye });
    let points: Vec<_> = vertices
        .iter()
        .map(|v| {
            let factor = perspective_scale(eye, v.2);
            Point::new(origin.x + v.0 * factor, origin.y + v.1 * factor)
        })
        .collect();
    if points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return Err("Revolve projection is not finite".into());
    }
    let area = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
        .map(|(a, b)| (a.x - origin.x) * (b.y - origin.y) - (b.x - origin.x) * (a.y - origin.y))
        .sum::<f64>();
    if area.abs() < 1e-10 {
        return Ok(None);
    }
    if material::shades(&o) {
        let seen = |n: &V3| if n.dot(normal) < 0.0 { V3(-n.0, -n.1, -n.2) } else { *n };
        let corners: Vec<material::Lit> = normals
            .map(|normals| normals.iter().zip(vertices).map(|(n, v)| material::lit(&o, seen(n), material::to_eye(eye, *v), light)).collect())
            .unwrap_or_default();
        let shading = Shading::of(&points, &corners, material::lit(&o, normal, material::to_eye(eye, centre), light));
        return Ok(Some(Face {
            points,
            depth: vertices.iter().map(|v| v.2).sum::<f64>() / vertices.len() as f64,
            normal: [normal.0, normal.1, normal.2],
            brightness: shading.brightness,
            gradient: shading.gradient,
            illumination: shading.illumination,
            light_gradient: shading.light_gradient,
            rgb_gradient: shading.rgb_gradient,
            highlight: Some(shading.highlight),
            outline: None,
            cap: false,
            visibility_pieces: None,
            surface: None,
            end: None,
            plane,
        }));
    }
    let (brightness, gradient) = if let Some(normals) = normals {
        let values: Vec<_> = normals
            .iter()
            .map(|n| {
                let n = if n.dot(normal) < 0.0 { V3(-n.0, -n.1, -n.2) } else { *n };
                brightness(&o, n, light)
            })
            .collect();
        let brightness = if values.is_empty() { flat_brightness } else { values.iter().sum::<f64>() / values.len() as f64 };
        (brightness, ShadeGradient::triangle(&points, &values))
    } else {
        (flat_brightness, None)
    };
    let (illumination, light_gradient) = if let Some(normals) = normals {
        let normals: Vec<_> = normals.iter().map(|n| if n.dot(normal) < 0.0 { V3(-n.0, -n.1, -n.2) } else { *n }).collect();
        let mut rgb = [0.0; 3];
        for n in &normals {
            for (out, value) in rgb.iter_mut().zip(illumination(&o, *n, light)) {
                *out += value;
            }
        }
        let rgb = if normals.is_empty() { illumination(&o, normal, light) } else { rgb.map(|v| v / normals.len() as f64) };
        let ramp = if o.shade && o.lights.is_none() && o.light_color != [1.0; 3] {
            let values: Vec<_> = normals.iter().map(|n| direct_light(&o, *n, light)).collect();
            ShadeGradient::triangle(&points, &values).map(|diffuse| LightGradient { diffuse, ambient: o.ambient, color: o.light_color })
        } else {
            None
        };
        (rgb, ramp)
    } else {
        (illumination(&o, normal, light), None)
    };
    let rgb_gradient = normals.filter(|_| o.shade && o.lights.is_some()).and_then(|normals| {
        let values: Vec<_> =
            normals.iter().map(|n| unclipped_illumination(&o, if n.dot(normal) < 0.0 { V3(-n.0, -n.1, -n.2) } else { *n }, light)).collect();
        RgbGradient::triangle(&points, &values)
    });
    Ok(Some(Face {
        points,
        depth: vertices.iter().map(|v| v.2).sum::<f64>() / vertices.len() as f64,
        normal: [normal.0, normal.1, normal.2],
        brightness,
        gradient,
        illumination,
        light_gradient,
        rgb_gradient,
        highlight: None,
        outline: None,
        cap: false,
        visibility_pieces: None,
        surface: None,
        end: None,
        plane,
    }))
}

/// A face's lighting under a material other than [`Material::DEFAULT`].
pub(crate) struct Shading {
    pub(crate) brightness: f64,
    pub(crate) gradient: Option<ShadeGradient>,
    pub(crate) illumination: [f64; 3],
    /// The tone ramp with the face's mean hue for mapped graphics. Proportional, unclipped RGB
    /// channels share this ramp exactly; independent channel placements retain only their mean hue.
    pub(crate) light_gradient: Option<LightGradient>,
    pub(crate) rgb_gradient: Option<RgbGradient>,
    pub(crate) highlight: Highlight,
}

impl Shading {
    /// The lighting of a face drawn at `points` whose corners are lit as `corners` (none for a
    /// flatly shaded face) and whose own normal is lit as `flat`. A face with corner values takes
    /// their mean; three corners also give the smooth ramps.
    pub(crate) fn of(points: &[Point], corners: &[material::Lit], flat: material::Lit) -> Self {
        let mean = |pick: fn(&material::Lit) -> [f64; 3]| -> [f64; 3] {
            if corners.is_empty() {
                return pick(&flat);
            }
            let mut sum = [0.0; 3];
            for c in corners {
                for (s, v) in sum.iter_mut().zip(pick(c)) {
                    *s += v;
                }
            }
            sum.map(|s| s / corners.len() as f64)
        };
        let illumination = mean(|l| l.paint).map(|v| v.clamp(0.0, 1.0));
        let average = |rgb: [f64; 3]| (rgb[0] + rgb[1] + rgb[2]) / 3.0;
        let paints: Vec<[f64; 3]> = corners.iter().map(|c| c.paint).collect();
        let overs: Vec<[f64; 3]> = corners.iter().map(|c| c.over).collect();
        let tones: Vec<f64> = paints.iter().map(|p| average(p.map(|v| v.clamp(0.0, 1.0)))).collect();
        let brightness = average(illumination);
        let gradient = ShadeGradient::triangle(points, &tones);
        let rgb_gradient = RgbGradient::triangle(points, &paints);
        let light_gradient = rgb_gradient.map(|rgb| LightGradient {
            diffuse: gradient.unwrap_or(ShadeGradient {
                start: rgb.channels[0].start,
                end: rgb.channels[0].start,
                brightness: [tones.iter().sum::<f64>() / tones.len() as f64; 2],
            }),
            ambient: 0.0,
            color: if brightness == 0.0 || illumination == [illumination[0]; 3] { [1.0; 3] } else { illumination.map(|v| v / brightness) },
        });
        Self {
            brightness,
            gradient,
            illumination,
            light_gradient,
            rgb_gradient,
            highlight: Highlight { flat: mean(|l| l.over), ramp: RgbGradient::triangle(points, &overs) },
        }
    }
}

/// Evaluate a profile in document space. All subpaths share one axis from `bounds`.
/// Invalid or excessively complex inputs return an error, never a partial surface.
pub fn revolve(path: &PathData, bounds: Rect, options: Revolve) -> Result<Vec<Face>, String> {
    revolve_faces(path, options.fill_rule, bounds, options, None)
}

/// [`revolve`]'s faces as facets, back to front, for the classic surfaces: each keeps its
/// view-space normal, and its brightness and illumination are those of `options`.
pub fn revolve_facets(path: &PathData, bounds: Rect, options: Revolve) -> Result<Vec<Facet>, String> {
    RevolveBudget::default().facets(path, bounds, options)
}

/// Counts the points and faces of numbered Revolve profiles after splitting at contour crossings.
#[derive(Default)]
pub struct RevolveBudget {
    points: usize,
    faces: usize,
    kept_points: usize,
    kept_faces: usize,
}

impl RevolveBudget {
    /// Sweep one profile, counting its drawn faces against the shared budget.
    pub fn faces(&mut self, path: &PathData, bounds: Rect, options: Revolve) -> Result<Vec<Face>, String> {
        revolve_sweep(path, options.fill_rule, bounds, options, (true, self), None, None).map(|(faces, _)| faces)
    }

    /// Sweep one profile as facets against the shared budget.
    pub fn facets(&mut self, path: &PathData, bounds: Rect, options: Revolve) -> Result<Vec<Facet>, String> {
        Ok(self.faces(path, bounds, options)?.into_iter().map(Facet::of_face).collect())
    }
}

const TOO_COMPLEX_PROFILE: &str = "Revolve profile is too complex";
const TOO_COMPLEX_SURFACE: &str = "Revolve surface is too complex; reduce Segments or simplify the profile";

/// The samples each curved segment takes when `paths`, the profiles of one object's surfaces, are
/// revolved with `options`: [`CURVE_SAMPLES`] when every surface fits the limits together, else as
/// many as fit, the same number for every curve. An error when [`MIN_CURVE_SAMPLES`] do not fit.
/// The count is made before any face is built.
pub fn revolve_curve_samples<'a>(paths: impl IntoIterator<Item = &'a PathData>, options: Revolve) -> Result<usize, String> {
    let o = options.sanitized();
    let steps = o.steps();
    let per_edge = if o.shade && o.smooth_shading { steps.saturating_mul(2) } else { steps };
    let (mut anchors, mut contours, mut lines, mut curves, mut caps) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for sp in paths.into_iter().flat_map(|p| &p.subpaths) {
        anchors = anchors.saturating_add(sp.anchors.len());
        contours += 1;
        if anchors > MAX_PROFILE_POINTS || contours > MAX_PROFILE_POINTS {
            return Err(TOO_COMPLEX_PROFILE.into());
        }
        charge(sp.anchors.len())?;
        let segments = if sp.closed { sp.anchors.len() } else { sp.anchors.len().saturating_sub(1) };
        for i in 0..segments {
            if sp.segment_is_line(i) {
                lines += 1;
            } else {
                curves += 1;
            }
        }
        if o.cap_ends && !sp.closed && segments > 0 {
            caps += 2;
        }
    }
    let points = MAX_PROFILE_POINTS.saturating_sub(contours);
    if lines.saturating_add(curves.saturating_mul(MIN_CURVE_SAMPLES)) > points {
        return Err(TOO_COMPLEX_PROFILE.into());
    }
    // A partial sweep with caps closes each of its two cut sides with a face for each outline,
    // planned here as one for each contour.
    let cut_sides = if o.cap_ends && o.angle > 0.0 && o.angle < 360.0 { contours.saturating_mul(2) } else { 0 };
    let edges = (MAX_REVOLVE_FACES.saturating_sub(caps.saturating_mul(steps)).saturating_sub(cut_sides) / per_edge).min(points);
    if curves == 0 {
        return if lines > edges { Err(TOO_COMPLEX_SURFACE.into()) } else { Ok(CURVE_SAMPLES) };
    }
    let samples = (edges.saturating_sub(lines) / curves).min(CURVE_SAMPLES);
    if samples < MIN_CURVE_SAMPLES { Err(TOO_COMPLEX_SURFACE.into()) } else { Ok(samples) }
}

/// Most work the search for holes does: each winding test counts its contour's elements, and each
/// contour placed in a cell of the grid or looked at as a candidate for a point counts one.
const MAX_HOLE_WORK: usize = 16_000_000;

/// Most cells along each side of the grid the search for holes sorts contours into.
const MAX_HOLE_GRID: usize = 256;

/// For each segment of each subpath of `path`, whether it walls a hole under `rule`: the fill is
/// outside its closed contour at the segment's middle and not inside. An error past
/// [`MAX_HOLE_WORK`].
#[cfg(test)]
fn hole_segments(path: &PathData, rule: FillRule) -> Result<Vec<Vec<bool>>, String> {
    hole_segments_counted(path, rule).map(|(holes, _)| holes)
}

/// [`hole_segments`] and the work it did.
#[cfg(test)]
fn hole_segments_counted(path: &PathData, rule: FillRule) -> Result<(Vec<Vec<bool>>, usize), String> {
    let mut search = HoleSearch::new(path, rule)?;
    let mut holes = Vec::with_capacity(path.subpaths.len());
    for (i, sp) in path.subpaths.iter().enumerate() {
        let segments = if sp.closed { sp.anchors.len() } else { 0 };
        holes.push((0..segments).map(|segment| search.is_hole(i, sp.segment(segment).eval(0.5))).collect::<Result<Vec<_>, _>>()?);
    }
    Ok((holes, search.work))
}

/// The closed contours of a profile sorted into a grid over the bounds of them all, each listed in
/// the cells its bounds reach into, to find which parts of the profile's edges wall a hole under
/// its fill rule. A point is tested only against the contours of its cell. Every test counts
/// toward [`MAX_HOLE_WORK`].
struct HoleSearch {
    /// Each subpath's outline, its bounds, and for a closed one which way it winds.
    contours: Vec<(BezPath, Rect, Option<i32>)>,
    rule: FillRule,
    area: Option<Rect>,
    side: usize,
    grid: Vec<Vec<usize>>,
    work: usize,
}

impl HoleSearch {
    fn new(path: &PathData, rule: FillRule) -> Result<Self, String> {
        // Each contour takes a profile point, as in `revolve_curve_samples`.
        if path.subpaths.len() > MAX_PROFILE_POINTS {
            return Err(TOO_COMPLEX_PROFILE.into());
        }
        let contours: Vec<(BezPath, Rect, Option<i32>)> = path
            .subpaths
            .iter()
            .map(|sp| {
                let contour = PathData::new(vec![sp.clone()]).to_bezpath();
                let bounds = contour.bounding_box();
                let direction = sp.closed.then(|| if contour.area() < 0.0 { -1 } else { 1 });
                (contour, bounds, direction)
            })
            .collect();
        let closed = || contours.iter().enumerate().filter(|(_, (_, _, d))| d.is_some());
        let area = closed().map(|(_, (_, b, _))| *b).reduce(|a, b| a.union(b));
        let side = ((closed().count() as f64).sqrt().ceil() as usize).clamp(1, MAX_HOLE_GRID);
        let mut search = HoleSearch { contours: vec![], rule, area, side, grid: vec![vec![]; side * side], work: 0 };
        for (j, (_, b, _)) in closed() {
            let cells = search.cells(*b);
            search.spend(cells.len())?;
            for c in cells {
                if let Some(c) = search.grid.get_mut(c) {
                    c.push(j);
                }
            }
        }
        search.contours = contours;
        Ok(search)
    }

    fn spend(&mut self, n: usize) -> Result<(), String> {
        charge(n)?;
        self.work = self.work.saturating_add(n);
        if self.work > MAX_HOLE_WORK { Err(TOO_COMPLEX_PROFILE.to_string()) } else { Ok(()) }
    }

    /// The grid cells `r` reaches into.
    fn cells(&self, r: Rect) -> Vec<usize> {
        let Some(a) = self.area else { return vec![] };
        let side = self.side;
        let at = |v: f64, lo: f64, hi: f64| {
            let span = hi - lo;
            if span > 0.0 { (((v - lo) / span * side as f64).floor().max(0.0) as usize).min(side - 1) } else { 0 }
        };
        let (x0, x1) = (at(r.x0, a.x0, a.x1), at(r.x1, a.x0, a.x1));
        let (y0, y1) = (at(r.y0, a.y0, a.y1), at(r.y1, a.y0, a.y1));
        (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| y * side + x)).collect()
    }

    /// The closed contours other than `own` whose bounds may meet `r`, each once.
    fn candidates(&mut self, own: usize, r: Rect) -> Result<Vec<usize>, String> {
        let mut out = vec![];
        for c in self.cells(r) {
            let listed = self.grid.get(c).map_or(&[][..], Vec::as_slice);
            out.extend(listed.iter().copied().filter(|j| *j != own));
        }
        self.spend(out.len())?;
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// Whether the edge of closed subpath `own` at `p` walls a hole: the fill is outside its
    /// contour there and not inside.
    fn is_hole(&mut self, own: usize, p: Point) -> Result<bool, String> {
        let Some(direction) = self.contours.get(own).and_then(|c| c.2) else { return Ok(false) };
        let mut others = 0i32;
        for j in self.candidates(own, Rect::from_points(p, p))? {
            let Some((contour, bounds, Some(_))) = self.contours.get(j) else { continue };
            if !bounds.contains(p) {
                continue;
            }
            let (elements, winding) = (contour.elements().len(), contour.winding(p));
            self.spend(elements)?;
            others += winding;
        }
        Ok(match self.rule {
            FillRule::EvenOdd => others % 2 != 0,
            FillRule::NonZero => others != 0 && others + direction == 0,
        })
    }

    /// The line from `a` to `b` on subpath `own`, cut where it crosses another closed contour: each
    /// part's end, the last one `b`, and whether that part walls a hole at its middle.
    fn parts(&mut self, own: usize, a: Point, b: Point) -> Result<Vec<(Point, bool)>, String> {
        let mut out = vec![];
        let mut from = 0.0;
        for t in self.crossings(own, a, b)?.into_iter().chain([1.0]) {
            let hole = self.is_hole(own, a.lerp(b, (from + t) * 0.5))?;
            out.push((if t < 1.0 { a.lerp(b, t) } else { b }, hole));
            from = t;
        }
        Ok(out)
    }

    /// How much of the length of the line from `a` to `b` on subpath `own` walls a hole.
    fn walled(&mut self, own: usize, a: Point, b: Point) -> Result<f64, String> {
        let mut from = a;
        Ok(self.parts(own, a, b)?.into_iter().fold(0.0, |sum, (end, hole)| {
            let length = std::mem::replace(&mut from, end).distance(end);
            if hole { sum + length } else { sum }
        }))
    }

    /// Where the line from `a` to `b` on closed subpath `own` crosses another closed contour, as
    /// sorted fractions of the way from `a` to `b`, strictly between them.
    fn crossings(&mut self, own: usize, a: Point, b: Point) -> Result<Vec<f64>, String> {
        if self.contours.get(own).and_then(|c| c.2).is_none() {
            return Ok(vec![]);
        }
        let line = craft_geom::kurbo::Line::new(a, b);
        let reach = Rect::from_points(a, b);
        let mut out = vec![];
        for j in self.candidates(own, reach)? {
            let Some((contour, bounds, Some(_))) = self.contours.get(j) else { continue };
            if bounds.x0 > reach.x1 || bounds.x1 < reach.x0 || bounds.y0 > reach.y1 || bounds.y1 < reach.y0 {
                continue;
            }
            let found: Vec<f64> = contour.segments().flat_map(|s| s.intersect_line(line)).map(|i| i.line_t).collect();
            self.spend(contour.elements().len())?;
            out.extend(found.into_iter().filter(|t| *t > 1e-9 && *t < 1.0 - 1e-9));
        }
        out.sort_by(f64::total_cmp);
        out.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
        Ok(out)
    }
}

/// How sanitized Revolve options `o` project a profile with `bounds`: about the axis at the
/// profile's middle height, with the eye as far as the swept radius or the height needs.
fn revolve_projection(bounds: Rect, o: Revolve) -> shadow::Projection {
    let axis = match o.edge {
        Edge::Left => bounds.x0 - o.offset,
        Edge::Right => bounds.x1 + o.offset,
    };
    let center_y = (bounds.y0 + bounds.y1) * 0.5;
    let radius = (bounds.x0 - axis).abs().max((bounds.x1 - axis).abs());
    let eye = eye_distance(o.perspective, radius.max(bounds.height().abs()).max(1.0));
    shadow::Projection { view: o, origin: Point::new(axis, center_y), eye }
}

/// The most faces one Revolve surface with sanitized options `o` holds. With graphics mapped, a
/// closed contour may take one more edge where its side is cut ([`ring_cut`]): the surface may
/// hold that edge's faces past [`MAX_REVOLVE_FACES`], which the profile was planned within.
fn revolve_face_limit(o: Revolve) -> usize {
    MAX_REVOLVE_FACES + if o.map_surface && !o.map_runs { o.steps().saturating_mul(2) } else { 0 }
}

/// [`revolve`], or with `mesh` the surface's faces before projection, kept there instead of drawn,
/// each turned out of the region `rule` fills.
fn revolve_faces(path: &PathData, rule: FillRule, bounds: Rect, options: Revolve, mesh: Option<&mut Vec<solid::Face3>>) -> Result<Vec<Face>, String> {
    let draw = mesh.is_none();
    revolve_sweep(path, rule, bounds, options, (draw, &mut RevolveBudget::default()), mesh, None).map(|(faces, _)| faces)
}

/// The faces of Revolve's surface before projection, kept in `faces` as [`revolve_faces`] keeps
/// them, and in `surface` where the corners of each face of the side lie on the side surface
/// ([`SurfaceCell`]), as the drawn faces place them. A sweep with [`Revolve::map_surface`] lays out
/// its side whole, of which only the longest contour of a compound profile has one, and a sweep with
/// [`Revolve::map_runs`] every contour's runs, numbered.
pub(crate) fn revolve_surface_faces(
    path: &PathData,
    rule: FillRule,
    bounds: Rect,
    options: Revolve,
    faces: &mut Vec<solid::Face3>,
    surface: &mut LaidOut,
    budget: &mut RevolveBudget,
) -> Result<(), String> {
    revolve_sweep(path, rule, bounds, options, (false, budget), Some(faces), Some(surface)).map(|_| ())
}

#[cfg(test)]
thread_local! {
    /// How many Revolve surfaces this thread has swept, for the tests.
    pub(crate) static REVOLVED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One contour's profile as a sweep takes it: its points, the tangents at the ends of each edge,
/// whether each edge walls a hole, how much of its length does (0 when the runs of the profile are
/// not laid out), and the contour's segment each edge was sampled from.
#[derive(Default)]
struct Swept {
    points: Vec<Point>,
    tangents: Vec<[Vec2; 2]>,
    holes: Vec<bool>,
    walled: Vec<f64>,
    segments: Vec<usize>,
}

impl Swept {
    /// Add point `p`, counted in `count`. More than `limit` points is an error.
    fn point(&mut self, p: Point, (count, limit): (&mut usize, usize)) -> Result<(), String> {
        self.points.push(p);
        *count += 1;
        if *count > limit { Err(TOO_COMPLEX_PROFILE.into()) } else { Ok(()) }
    }

    /// Add the edge from the last point to `end`, sampled from `segment`, and whether it walls a
    /// hole. Its end is counted as [`Swept::point`] counts it.
    fn edge(&mut self, (end, hole): (Point, bool), tangents: [Vec2; 2], segment: usize, counted: (&mut usize, usize)) -> Result<(), String> {
        self.tangents.push(tangents);
        self.holes.push(hole);
        self.walled.push(self.points.last().filter(|_| hole).map_or(0.0, |from| from.distance(end)));
        self.segments.push(segment);
        self.point(end, counted)
    }

    /// Add the edge from `a` to `b` in `parts`. With `smooth`, the tangent where two parts meet is
    /// between the edge's own `tangents`, by the share of its length.
    fn edge_in_parts(
        &mut self,
        [a, b]: [Point; 2],
        parts: &[(Point, bool)],
        tangents: [Vec2; 2],
        smooth: bool,
        segment: usize,
        (count, limit): (&mut usize, usize),
    ) -> Result<(), String> {
        let [mut from, last] = tangents;
        for &(end, hole) in parts {
            let to = if smooth && end != b {
                let share = a.distance(end) / a.distance(b);
                tangents[0] + (last - tangents[0]) * share
            } else {
                last
            };
            self.edge((end, hole), [from, to], segment, (&mut *count, limit))?;
            from = to;
        }
        Ok(())
    }
}

/// The rings that close the first and last points of an open `profile` swept about `axis`, with
/// caps on: none for an end on the axis, or when the two ends meet.
fn cap_rings(
    profile: &[Point],
    closed: bool,
    axis: f64,
    bounds: Rect,
    o: Revolve,
    steps: usize,
    curve_budget: &mut usize,
) -> Result<[Option<caps::Ring>; 2], String> {
    let mut rings = [None, None];
    if o.cap_ends
        && !closed
        && let [first, .., last] = profile
        && first.distance(*last) > 1e-10
    {
        for (ring, end) in rings.iter_mut().zip([first, last]) {
            if (end.x - axis).abs() > 1e-10 {
                charge(steps.saturating_mul(FACE))?;
                *ring = Some(caps::Ring::new(*end, bounds, o, steps, curve_budget)?);
            }
        }
    }
    Ok(rings)
}

/// Where a sweep places a profile: about the axis at `axis` and the middle height `center_y`,
/// turned through `sweep` radians in `steps` steps, with the sanitized options `o`.
struct Sweeping {
    o: Revolve,
    axis: f64,
    center_y: f64,
    sweep: f64,
    steps: usize,
}

impl Sweeping {
    /// Profile point `p` turned to the end of step `step`, in view space.
    fn vertex(&self, p: Point, step: usize) -> V3 {
        let (s, c) = (self.sweep * step as f64 / self.steps as f64).sin_cos();
        self.o.rotate(V3((p.x - self.axis) * c, p.y - self.center_y, (p.x - self.axis) * s))
    }
}

/// The end `index` (0 the first, 1 the last) of `profile` and the way its cap faces along the axis:
/// the sign of the end's y less its neighbor's, or with the two level, -1 for an end above the
/// middle height `center_y` and 1 otherwise.
fn cap_outward(profile: &[Point], index: usize, center_y: f64) -> Option<(Point, f64)> {
    let neighbours = if index == 0 { profile.first().zip(profile.get(1)) } else { profile.last().zip(profile.get(profile.len().saturating_sub(2))) };
    neighbours.map(|(end, neighbour)| {
        let dy = end.y - neighbour.y;
        let outward = if dy.abs() > 1e-10 {
            dy.signum()
        } else if end.y < center_y {
            -1.0
        } else {
            1.0
        };
        (*end, outward)
    })
}

/// Keep for a mesh the faces of one contour's profile `s`, which runs round the region it sweeps as
/// `turn` says (its holes' walls turned the other way): a quad for each edge at each step, then for
/// each end in `caps` (0 the first, 1 the last) the disk, or for a sweep of less than a full turn
/// the sector with its center on the axis. `keep` keeps one face with its outward normal and, for a
/// quad of the side that `surface` lays out, the surface it lies on and where each of its corners
/// lies there ([`SurfaceCell`]); its error, or an edge with invalid coordinates, stops the faces.
fn keep_profile(
    at: &Sweeping,
    s: &Swept,
    turn: f64,
    caps: &[usize],
    surface: Option<SurfaceLayout<'_>>,
    mut keep: impl FnMut(Vec<V3>, V3, Option<(usize, [Point; 4])>, MeshPart, solid::Attrs) -> Result<(), String>,
) -> Result<(), String> {
    let (o, steps) = (at.o, at.steps);
    // For the mesh's texture, the side runs around the sweep (0 to 1 from its start) and along the
    // profile (0 to 1 from its first point); each end cap spans its disk.
    let mut profile = Vec::with_capacity(s.points.len());
    let mut length = 0.0;
    for (k, p) in s.points.iter().enumerate() {
        if let Some(q) = k.checked_sub(1).and_then(|k| s.points.get(k)) {
            length += q.distance(*p);
        }
        profile.push(length);
    }
    let along = |k: usize| if length > 1e-12 { (profile.get(k).copied().unwrap_or(0.0) / length).clamp(0.0, 1.0) } else { 0.5 };
    let around = |j: usize| j as f64 / steps.max(1) as f64;
    for (i, (pair, hole)) in s.points.windows(2).zip(&s.holes).enumerate() {
        let [a, b] = pair else { continue };
        let turn = if *hole { -turn } else { turn };
        if ![a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite() && v.abs() <= 1e8) {
            return Err("Revolve profile contains invalid coordinates".into());
        }
        for j in 0..steps {
            let [v0, v1, v2, v3] = [at.vertex(*a, j), at.vertex(*b, j), at.vertex(*b, j + 1), at.vertex(*a, j + 1)];
            // The edge's outward normal in the profile's plane (distance from the axis, height),
            // swept to the middle of the step.
            let (dr, dy) = ((b.x - a.x) * turn, (b.y - a.y) * turn);
            let (sin, cos) = (at.sweep * (j as f64 + 0.5) / steps as f64).sin_cos();
            // The corners on the side surface, as the drawn faces place them.
            let uv = surface.and_then(|corners| corners(i, [*a, *b], j));
            let (u0, u1, w0, w1) = (around(j), around(j + 1), along(i), along(i + 1));
            let texture = solid::Attrs::Corners(vec![vec![([u0, w0], None), ([u0, w1], None), ([u1, w1], None), ([u1, w0], None)]]);
            keep(vec![v0, v1, v2, v3], o.rotate(V3(dy * cos, -dr, dy * sin)), uv, MeshPart::Side, texture)?;
        }
    }
    for &index in caps {
        let Some((end, outward)) = cap_outward(&s.points, index, at.center_y) else { continue };
        let mut cap: Vec<V3> = (0..=steps).map(|j| at.vertex(end, j)).collect();
        if o.angle >= 360.0 {
            cap.pop();
        } else {
            cap.insert(0, o.rotate(V3(0.0, end.y - at.center_y, 0.0)));
        }
        let r = (end.x - at.axis).abs();
        let plane = solid::PlaneUv {
            origin: o.rotate(V3(0.0, end.y - at.center_y, 0.0)),
            x: o.rotate(V3(1.0, 0.0, 0.0)),
            y: o.rotate(V3(0.0, 0.0, 1.0)),
            area: Rect::new(-r, -r, r, r),
        };
        keep(cap, o.rotate(V3(0.0, outward, 0.0)), None, MeshPart::Cap, solid::Attrs::Planar(plane))?;
    }
    Ok(())
}

/// How a contour's side lies on its surfaces ([`SurfaceCell`]): for an edge of its profile by index,
/// that edge's ends and a step, the surface of the quad the edge sweeps in the step and the surface
/// point of each of the quad's corners. `None` for a quad on no surface.
type SurfaceLayout<'a> = &'a dyn Fn(usize, [Point; 2], usize) -> Option<(usize, [Point; 4])>;

/// Where the corners of the faces of the mesh of Revolve or Extrude & Bevel lie on its side
/// unrolled: the index of a face among the faces kept, and the surface point of each of its four
/// corners, in order.
pub(crate) type SurfaceQuads = Vec<(usize, [Point; 4])>;

/// Where the corners of the faces of the mesh of Extrude & Bevel or Revolve lie on its surfaces laid
/// out flat.
#[derive(Clone, Debug, Default)]
pub(crate) struct LaidOut {
    /// On the side unrolled, with [`Extrude::map_surface`] or [`Revolve::map_surface`].
    pub(crate) side: SurfaceQuads,
    /// On the numbered walls and bevels, with [`Extrude::map_surfaces`], or on the runs of Revolve's
    /// profile, with [`Revolve::map_runs`].
    pub(crate) numbered: SurfaceQuads,
    /// The surface each of `numbered` lies on, as [`MapCell::surface`] counts them.
    pub(crate) surfaces: Vec<usize>,
}

/// Twice the signed area of the polygon `ring`.
fn ring_area(ring: &[Point]) -> f64 {
    ring.iter().zip(ring.iter().cycle().skip(1)).take(ring.len()).map(|(p, q)| p.x * q.y - q.x * p.y).sum()
}

/// The region a cut side of a partial sweep closes for one contour's profile `points`, in the
/// profile's plane and in the order the profile runs: a closed contour's own area, or an open one
/// closed along the axis at `axis` from its last end back to its first. An open contour whose ends
/// meet is taken as closed. The region is given as the loops the nonzero rule fills, so one that
/// crosses itself, such as a bow tie, gives a loop for each part it encloses. None when the contour
/// encloses no area. An error when finding its crossings takes more steps than are left
/// ([`work::charge_union`]).
fn cut_region(points: &[Point], closed: bool, axis: f64) -> Result<Vec<Vec<Point>>, String> {
    let ring = cut_ring(points, closed, axis);
    if ring.len() < 3 {
        return Ok(vec![]);
    }
    let crossed = PathData::new(vec![craft_geom::SubPath::polyline(&ring, true)]);
    charge_union(&crossed)?;
    // A loop thinner than 0.000001 pt is left out, as the solids' rings leave out such debris.
    Ok(match craft_pathops::try_unite_all_with(&[(&crossed, FillRule::NonZero)], 1e-6) {
        Ok(loops) => loops
            .subpaths
            .iter()
            .map(|s| s.anchors.iter().map(|a| a.p).collect::<Vec<_>>())
            .filter(|l| l.len() >= 3 && ring_area(l).abs() > 1e-10)
            .collect(),
        // Past the boolean's limits the region is kept as the profile draws it, as the solids'
        // rings keep theirs.
        Err(_) if ring_area(&ring).abs() > 1e-10 => vec![ring],
        Err(_) => vec![],
    })
}

/// The ring around the region of one contour's profile `points` ([`cut_region`]), without repeated
/// points or a last point that repeats the first.
fn cut_ring(points: &[Point], closed: bool, axis: f64) -> Vec<Point> {
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return vec![] };
    let mut ring = points.to_vec();
    if !closed && first.distance(last) > 1e-10 {
        ring.extend([Point::new(axis, last.y), Point::new(axis, first.y)]);
    }
    ring.dedup_by(|a, b| a.distance(*b) <= 1e-10);
    while ring.len() > 1 && ring.first().zip(ring.last()).is_some_and(|(a, b)| a.distance(*b) <= 1e-10) {
        ring.pop();
    }
    ring
}

/// The steps at whose ends the two cut sides of a partial sweep lie, each with its outward normal
/// before the view's rotation: the start faces back against the sweep, the end on along it.
fn cut_sides(at: &Sweeping) -> [(usize, V3); 2] {
    // The profile lies on one side of the axis: the sweep turns it forward on the left and back on
    // the right.
    let side = if at.o.edge == Edge::Left { 1.0 } else { -1.0 };
    let (s, c) = at.sweep.sin_cos();
    [(0, V3(0.0, 0.0, -side)), (at.steps, V3(-s * side, 0.0, c * side))]
}

/// Whether `p` lies inside the polygon `ring`.
fn ring_contains(ring: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)).take(ring.len()) {
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
    }
    inside
}

/// The regions `regions` (turned as [`oriented`] gives them) grouped into the faces of one cut
/// side: each outline, counterclockwise, first, with the holes, clockwise, that the smallest outline
/// around them holds.
fn cut_groups(regions: &[Vec<Point>]) -> Vec<Vec<&Vec<Point>>> {
    let bounds = |r: &[Point]| r.iter().fold(Rect::new(f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY), |b, p| b.union_pt(*p));
    // Each outline with its bounds and area, and the holes it holds.
    let mut groups: Vec<(Rect, f64, Vec<&Vec<Point>>)> =
        regions.iter().filter(|r| ring_area(r) > 0.0).map(|r| (bounds(r), ring_area(r), vec![r])).collect();
    for hole in regions.iter().filter(|r| ring_area(r) < 0.0) {
        let Some(&p) = hole.first() else { continue };
        let owner =
            groups.iter_mut().filter(|(b, _, g)| b.contains(p) && g.first().is_some_and(|o| ring_contains(o, p))).min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((_, _, g)) = owner {
            g.push(hole);
        }
    }
    groups.into_iter().map(|(_, _, g)| g).collect()
}

/// One face of the cut side of a partial sweep at the end of step `step`: an outline among the
/// regions ([`cut_groups`]) and its holes, turned there and drawn as one flat, evenly shaded face,
/// filled with the nonzero rule, so its holes stay open. The outline gives the face's shading,
/// depth and polygon. `None` when it is seen edge on.
fn cut_face(at: &Sweeping, regions: &[&Vec<Point>], step: usize, eye: Option<f64>, light: V3) -> Result<Option<Face>, String> {
    let origin = Point::new(at.axis, at.center_y);
    let turned: Vec<Vec<V3>> = regions.iter().map(|r| r.iter().map(|p| at.vertex(*p, step)).collect()).collect();
    let Some(vertices) = turned.first() else { return Ok(None) };
    let Some(mut face) = project_face(vertices, None, at.o, origin, eye, light)? else { return Ok(None) };
    let project = |v: &V3| {
        let factor = perspective_scale(eye, v.2);
        Point::new(origin.x + v.0 * factor, origin.y + v.1 * factor)
    };
    let drawn: Vec<Vec<Point>> = turned.iter().map(|c| c.iter().map(project).collect()).collect();
    if drawn.iter().flatten().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return Err("Revolve projection is not finite".into());
    }
    face.outline = Some(PathData::new(drawn.iter().map(|c| craft_geom::SubPath::polyline(c, true)).collect()));
    Ok(Some(face))
}

/// Both cut sides of a partial sweep drawn, a face for each outline among `regions` with its holes
/// ([`cut_face`]), those seen edge on left out; none for no regions. With [`Revolve::map_runs`] each
/// face names the cut side it is part of.
fn cut_faces(at: &Sweeping, regions: &[Vec<Point>], eye: Option<f64>, light: V3) -> Result<Vec<Face>, String> {
    // Each hole is looked for in every outline at most, and each corner is turned to both sides.
    let points = regions.iter().map(Vec::len).fold(0usize, usize::saturating_add);
    charge(points.saturating_mul(regions.len().saturating_add(2 * POINT)))?;
    let groups = cut_groups(regions);
    let mut out = vec![];
    for ((step, _), end) in cut_sides(at).into_iter().zip(runs::cut_kinds(at.o.edge)) {
        for group in &groups {
            let face = cut_face(at, group, step, eye, light)?;
            out.extend(face.map(|face| Face { end: at.o.map_runs.then_some(end), ..face }));
        }
    }
    Ok(out)
}

/// Which way the profile `points`, `closed` or not, runs round the region it sweeps about `axis`
/// (closed against the axis at its ends when it is open): 1 or -1.
fn turn_of(points: &[Point], closed: bool, axis: f64) -> f64 {
    let mut ring: Vec<(f64, f64)> = points.iter().map(|p| (p.x - axis, p.y)).collect();
    if let (false, Some(first), Some(last)) = (closed, points.first(), points.last()) {
        ring.extend([(0.0, last.y), (0.0, first.y)]);
    }
    let area: f64 = ring.iter().zip(ring.iter().cycle().skip(1)).take(ring.len()).map(|(p, q)| p.0 * q.1 - q.0 * p.1).sum();
    if area < 0.0 { -1.0 } else { 1.0 }
}

/// The profiles whose regions the cut sides of a partial sweep close, contour by contour, each with
/// whether its contour is closed: those of the profile drawn, and those of the profile kept for a
/// mesh. Each profile is added as its faces are swept, with any anchor [`ring_cut`] adds, so the
/// cut sides have a corner at every corner of the edges they share with the side.
struct CutRegions {
    /// A partial sweep with caps: there are cut sides to close.
    on: bool,
    drawn: Vec<(Vec<Point>, bool)>,
    kept: Vec<(Vec<Point>, bool)>,
}

/// The loops of one contour's region turned so the region runs counterclockwise in the profile's
/// plane: filled with the nonzero rule, it fills. Its largest loop decides, and loops inside it that
/// run the other way stay holes of it.
fn outlined(mut loops: Vec<Vec<Point>>) -> Vec<Vec<Point>> {
    let largest = loops.iter().map(|l| ring_area(l)).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or_default();
    if largest < 0.0 {
        loops.iter_mut().for_each(|l| l.reverse());
    }
    loops
}

/// The regions the cut sides of a partial sweep close for the profiles `contours`, as loops that
/// the nonzero rule fills: outlines run counterclockwise in the profile's plane and holes clockwise.
/// Each open contour closes its own region ([`cut_region`]). The closed contours together close
/// what `rule` fills of them, so a contour that walls a hole leaves it open, and the parts where
/// contours overlap are filled or left open as `rule` fills them; a closed contour alone closes its
/// own region. Every corner of the closed contours' profiles on the region's edge stays a corner
/// of it. An error when the closed contours pass the limits of combining them.
fn cut_loops(contours: &[(Vec<Point>, bool)], rule: FillRule, axis: f64) -> Result<Vec<Vec<Point>>, String> {
    let mut out = vec![];
    let mut rings = vec![];
    for (points, closed) in contours {
        if *closed {
            rings.push(points);
        } else {
            out.extend(outlined(cut_region(points, false, axis)?));
        }
    }
    match rings.as_slice() {
        [] => {}
        [one] => out.extend(outlined(cut_region(one, true, axis)?)),
        _ => {
            let subpaths = rings.iter().map(|r| cut_ring(r, true, axis)).filter(|r| r.len() >= 3).map(|r| craft_geom::SubPath::polyline(&r, true));
            let path = PathData::new(subpaths.collect());
            charge_union(&path)?;
            let filled = craft_pathops::try_unite_all_with(&[(&path, rule)], 1e-6).map_err(|_| TOO_COMPLEX_PROFILE.to_string())?;
            // The union gives outlines counterclockwise and holes clockwise. A loop thinner than
            // 0.000001 pt is left out, as in [`cut_region`].
            out.extend(
                filled
                    .subpaths
                    .iter()
                    .map(|s| s.anchors.iter().map(|a| a.p).collect::<Vec<_>>())
                    .filter(|l| l.len() >= 3 && ring_area(l).abs() > 1e-10),
            );
        }
    }
    Ok(out)
}

impl CutRegions {
    /// The regions of a sweep with sanitized options `o`, none yet.
    fn new(o: Revolve) -> Self {
        Self { on: o.cap_ends && o.angle > 0.0 && o.angle < 360.0, drawn: vec![], kept: vec![] }
    }

    /// Add a contour's profile `s`, drawn or kept for a mesh as `kept` says.
    fn add(&mut self, s: &Swept, closed: bool, kept: bool) {
        if self.on {
            let to = if kept { &mut self.kept } else { &mut self.drawn };
            to.push((s.points.clone(), closed));
        }
    }

    /// Close the cut sides of sweep `at` about `axis`, the holes `rule` leaves left open: keep them
    /// for the mesh, if any, of `kept` (whether faces are drawn, the mesh, and the error that
    /// stopped it, as [`lose_mesh`] takes them) within `face_limit` faces, and give them drawn
    /// ([`cut_faces`]).
    fn close(
        &self,
        at: &Sweeping,
        (rule, axis): (FillRule, f64),
        kept: (bool, &mut Option<&mut Vec<solid::Face3>>, &mut Option<String>),
        face_limit: usize,
        eye: Option<f64>,
        light: V3,
    ) -> Result<Vec<Face>, String> {
        let (draw, mesh, lost) = kept;
        let result = match mesh.as_deref_mut() {
            Some(m) => cut_loops(&self.kept, rule, axis).and_then(|loops| {
                keep_cuts(at, &loops, |contours, normal, attrs| {
                    m.push(solid::Face3 { contours, normal, part: MeshPart::Cut, attrs });
                    if m.len() > face_limit { Err(TOO_COMPLEX_SURFACE.to_string()) } else { Ok(()) }
                })
            }),
            None => Ok(()),
        };
        if let Err(e) = result {
            lose_mesh(draw, mesh, lost, e)?;
        }
        if !draw {
            return Ok(vec![]);
        }
        cut_faces(at, &cut_loops(&self.drawn, rule, axis)?, eye, light)
    }
}

/// Keep for a mesh the two cut sides of a partial sweep: the loops `loops` of their regions
/// ([`cut_loops`]) turned to each side. Outlines run one way round and holes the other, so the mesh
/// leaves the holes open. `keep` keeps one face with its outward normal and where its corners lie
/// on its texture: each corner's profile point in the bounds of the loops.
fn keep_cuts(at: &Sweeping, loops: &[Vec<Point>], mut keep: impl FnMut(Vec<Vec<V3>>, V3, solid::Attrs) -> Result<(), String>) -> Result<(), String> {
    if loops.is_empty() {
        return Ok(());
    }
    let area = solid::rings_bounds(loops.iter().map(Vec::as_slice));
    for (step, normal) in cut_sides(at) {
        let contours = loops.iter().map(|r| r.iter().map(|p| at.vertex(*p, step)).collect()).collect();
        // A profile point goes to view space by one affine map at each step.
        let origin = at.vertex(Point::ZERO, step);
        let (x, y) = (at.vertex(Point::new(1.0, 0.0), step).sub(origin), at.vertex(Point::new(0.0, 1.0), step).sub(origin));
        keep(contours, at.o.rotate(normal), solid::Attrs::Planar(solid::PlaneUv { origin, x, y, area }))?;
    }
    Ok(())
}

/// Keep no more faces for a mesh after error `e`, which is the result when no face is drawn.
fn lose_mesh(draw: bool, mesh: &mut Option<&mut Vec<solid::Face3>>, lost: &mut Option<String>, e: String) -> Result<(), String> {
    if !draw {
        return Err(e);
    }
    *mesh = None;
    lost.get_or_insert(e);
    Ok(())
}

/// [`revolve`]'s faces when `draw`, and with `mesh` the surface's faces before projection kept
/// there from the same sweep, each turned out of the region `rule` fills. While faces are drawn, an
/// error keeping faces for the mesh stops only the mesh: the error comes back beside the faces
/// drawn, and `mesh` keeps no more faces. Without `draw` that error is the result. With `surface`,
/// the faces kept of the side that carries graphics are listed there with their corners on its
/// surface ([`revolve_surface_faces`]).
fn revolve_sweep(
    path: &PathData,
    rule: FillRule,
    bounds: Rect,
    options: Revolve,
    (draw, budget): (bool, &mut RevolveBudget),
    mut mesh: Option<&mut Vec<solid::Face3>>,
    mut surface: Option<&mut LaidOut>,
) -> Result<(Vec<Face>, Option<String>), String> {
    #[cfg(test)]
    REVOLVED.with(|n| n.set(n.get() + 1));
    let o = options.sanitized();
    let curve_samples = match o.curve_samples {
        Some(samples) => samples.clamp(1, CURVE_SAMPLES),
        None => revolve_curve_samples([path], o)?,
    };
    let mut lost = None;
    // For a mesh, each piece of a closed contour's edge is cut where it crosses another contour, so
    // each part's normal turns toward a hole only where it walls one.
    let mut search = None;
    if mesh.is_some() {
        match HoleSearch::new(path, rule) {
            Ok(s) => search = Some(s),
            Err(e) => lose_mesh(draw, &mut mesh, &mut lost, e)?,
        }
    }
    let mut local = RevolveBudget::default();
    let budget = if o.map_runs { budget } else { &mut local };
    let point_limit = MAX_PROFILE_POINTS - budget.points;
    let kept_point_limit = MAX_PROFILE_POINTS - budget.kept_points;
    let face_limit = revolve_face_limit(o) - budget.faces;
    let kept_face_limit = revolve_face_limit(o) - budget.kept_faces;
    // A face kept for a mesh: its normal follows from its corners.
    let keep = |mesh: &mut Vec<solid::Face3>, face: Vec<V3>, normal: V3, part: MeshPart, attrs: solid::Attrs| {
        mesh.push(solid::Face3 { contours: vec![face], normal, part, attrs });
        if mesh.len() > kept_face_limit { Err(TOO_COMPLEX_SURFACE.to_string()) } else { Ok(()) }
    };
    if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.is_finite() && v.abs() <= 1e8) {
        return Err("Revolve requires finite profile coordinates within 100 million points".into());
    }
    let shadow::Projection { origin: Point { x: axis, y: center_y }, eye, .. } = revolve_projection(bounds, o);
    let steps = o.steps();
    let sweep = o.angle.to_radians();
    let smooth = o.shade && o.smooth_shading;
    let [lx, ly, lz] = o.light_direction();
    let light = V3(lx, ly, lz);
    // The side surface's angle at each end of step `j` ([`SurfaceCell`]): from the middle of the
    // surface, increasing to the viewer's right. The middle is the middle of the part of the sweep
    // that faces the viewer before the rotation, and at most the angle that faces the viewer
    // straight on: 90° with the axis on the profile's left, 270° with it on the right. A sweep
    // with no part facing the viewer has its middle at half the sweep. A full turn is cut at the
    // back, at the edge between two steps nearest half a turn from the middle: each step is placed
    // by its own middle, within half a turn of the surface's middle, so the steps meet edge to
    // edge on either side of the cut.
    let middle = surface_middle(sweep, o.edge);
    let full = o.angle >= 360.0;
    let surface_angle = |j: usize| {
        let (from, to) = (sweep * j as f64 / steps as f64, sweep * (j + 1) as f64 / steps as f64);
        let half = (to - from) / 2.0;
        let mut start = middle - from;
        if full {
            start = (start - half + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI + half;
        }
        [start, start - (to - from)]
    };
    // Only the longest contour of a compound profile carries the graphics of a side that is one
    // surface. With runs every contour carries its own.
    let surface_contour = (o.map_surface && !o.map_runs).then(|| longest_contour(path, axis)).flatten();
    let runs = o.map_runs.then(|| runs::Runs::of(path, axis, sweep));
    // With runs, split drawn edges where they cross another contour, as for the mesh.
    let mut drawn_search = if draw && runs.is_some() { Some(HoleSearch::new(path, rule)?) } else { None };
    // The angles at the ends of step `j`, from the start of the sweep.
    let run_angle = |j: usize| [sweep * j as f64 / steps as f64, sweep * (j + 1) as f64 / steps as f64];
    let mut faces = Vec::new();
    let at = Sweeping { o, axis, center_y, sweep, steps };
    let vertex = |p: Point, step: usize| at.vertex(p, step);
    let normal = |tangent: Vec2, step: usize| {
        let (s, c) = (sweep * step as f64 / steps as f64).sin_cos();
        o.rotate(V3(tangent.y * c, -tangent.x, tangent.y * s).unit())
    };
    let mut mesh_cost = 0;
    let mut emit = |face: Option<Face>, cost: usize| -> Result<(), String> {
        if let Some(face) = face {
            faces.push(face);
            mesh_cost += cost;
            if mesh_cost > face_limit {
                return Err(TOO_COMPLEX_SURFACE.into());
            }
        }
        Ok(())
    };
    // The points of the profile drawn, and of the profile kept for the mesh, which takes the parts
    // its edges are cut into.
    let (mut count, mut kept_count) = (0, 0);
    let mut curve_budget = 0;
    // With caps, a partial sweep closes its two cut sides: the regions of every contour drawn, and
    // those kept for the mesh with whether each walls a hole.
    let mut cuts = CutRegions::new(o);
    for (contour, sp) in path.subpaths.iter().enumerate() {
        let (mut drawn, mut kept) = (Swept::default(), Swept::default());
        if let Some(first) = sp.anchors.first() {
            if draw {
                drawn.point(first.p, (&mut count, point_limit))?;
            }
            if mesh.is_some()
                && let Err(e) = kept.point(first.p, (&mut kept_count, kept_point_limit))
            {
                lose_mesh(draw, &mut mesh, &mut lost, e)?;
            }
        }
        let segments = if sp.closed { sp.anchors.len() } else { sp.anchors.len().saturating_sub(1) };
        // Bound work before sampling any data. Straight edges get one sample.
        if segments > MAX_PROFILE_POINTS {
            return Err(TOO_COMPLEX_PROFILE.into());
        }
        for i in 0..segments {
            let curve = sp.segment(i);
            let samples = if sp.segment_is_line(i) { 1 } else { curve_samples };
            charge(samples.saturating_mul(POINT))?;
            for k in 1..=samples {
                let t0 = (k - 1) as f64 / samples as f64;
                let t1 = k as f64 / samples as f64;
                let b = curve.eval(t1);
                let tangent = |t: f64| {
                    if !smooth {
                        return Vec2::ZERO;
                    }
                    let a = curve.eval(t0);
                    if samples == 1 {
                        return b - a;
                    }
                    let d = curve.deriv();
                    let v = d.eval(t).to_vec2();
                    if v.hypot2() > 1e-20 {
                        return v;
                    }
                    // Repeated endpoint handles still have a one-sided curve tangent.
                    let v = d.eval(t.clamp(1e-7, 1.0 - 1e-7)).to_vec2();
                    if v.hypot2() > 1e-20 { v } else { b - a }
                };
                let ends = [tangent(t0), tangent(t1)];
                if draw {
                    let a = drawn.points.last().copied().unwrap_or(b);
                    let parts = drawn_search.as_mut().map(|search| search.parts(contour, a, b)).transpose()?;
                    drawn.edge_in_parts([a, b], parts.as_deref().unwrap_or(&[(b, false)]), ends, smooth, i, (&mut count, point_limit))?;
                }
                let Some(search) = search.as_mut().filter(|_| mesh.is_some()) else { continue };
                let a = kept.points.last().copied().unwrap_or(b);
                let added = search
                    .parts(contour, a, b)
                    .and_then(|parts| parts.into_iter().try_for_each(|part| kept.edge(part, ends, i, (&mut kept_count, kept_point_limit))));
                if let Err(e) = added {
                    lose_mesh(draw, &mut mesh, &mut lost, e)?;
                }
            }
        }
        // The two profiles start and end at the same points: the parts of the last edge end where
        // it does.
        let profile = if draw { &drawn.points } else { &kept.points };
        let rings = cap_rings(profile, sp.closed, axis, bounds, o, steps, &mut curve_budget)?;
        // Which way a profile runs round the region it sweeps (closed against the axis at its ends
        // when it is open), so the faces' normals point out of the solid. A closed contour that does
        // not touch the axis has its side cut opposite the middle of its outer side; an anchor goes
        // there, so no face runs across the cut. That one anchor is not counted against the limit
        // on the profile's points.
        let prepare = |s: &mut Swept| {
            let turn = turn_of(&s.points, sp.closed, axis);
            if sp.closed
                && surface_contour == Some(contour)
                && let Some((k, t)) = ring_cut(&s.points, axis)
                && let (Some(a), Some(b), Some([ta, tb]), Some(hole), Some(segment)) =
                    (s.points.get(k), s.points.get(k + 1), s.tangents.get(k).copied(), s.holes.get(k).copied(), s.segments.get(k).copied())
            {
                let point = *a + (*b - *a) * t;
                let middle = ta + (tb - ta) * t;
                s.points.insert(k + 1, point);
                s.tangents.splice(k..=k, [[ta, middle], [middle, tb]]);
                s.holes.insert(k + 1, hole);
                let walled = s.walled.get(k).copied().unwrap_or_default();
                s.walled.splice(k..=k, [walled * t, walled * (1.0 - t)]);
                s.segments.insert(k + 1, segment);
            }
            turn
        };
        // The faces swept from a profile of `points` points, two triangles for each edge and step.
        let swept = |points: usize| points.saturating_mul(steps).saturating_mul(2 * FACE);
        // The runs the profile `s` lies on, when each is its own surface.
        let on_runs =
            |s: &Swept, turn: f64| runs.as_ref().map(|r| r.layout(contour, &s.points, &s.segments, &s.walled, runs::unmirrored(turn, o.edge)));
        if let Some(m) = mesh.as_deref_mut() {
            charge(swept(kept.points.len()))?;
            let turn = prepare(&mut kept);
            cuts.add(&kept, sp.closed, true);
            let caps: Vec<usize> = rings.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|_| i)).collect();
            let on_runs = surface.is_some().then(|| on_runs(&kept, turn)).flatten();
            let along = (surface.is_some() && surface_contour == Some(contour)).then(|| along_profile(&kept.points, axis, sp.closed));
            let laid_out = |piece: usize, ends: [Point; 2], j: usize| match (&on_runs, &along) {
                (Some(layout), _) => layout.corners(piece, ends, axis, run_angle(j)),
                (None, Some(along)) => {
                    let [a, b] = ends;
                    Some((0, surface_corners(a, b, axis, along.get(piece).copied().unwrap_or_default(), surface_angle(j))))
                }
                (None, None) => None,
            };
            let kept = keep_profile(&at, &kept, turn, &caps, Some(&laid_out), |face, normal, uv, part, attrs| {
                keep(m, face, normal, part, attrs)?;
                if let (Some((k, uv)), Some(s)) = (uv, surface.as_deref_mut()) {
                    if o.map_runs {
                        s.numbered.push((m.len() - 1, uv));
                        s.surfaces.push(k);
                    } else {
                        s.side.push((m.len() - 1, uv));
                    }
                }
                Ok(())
            });
            if let Err(e) = kept {
                lose_mesh(draw, &mut mesh, &mut lost, e)?;
            }
        }
        if !draw {
            continue;
        }
        charge(swept(drawn.points.len()))?;
        let turn = prepare(&mut drawn);
        cuts.add(&drawn, sp.closed, false);
        let on_runs = on_runs(&drawn, turn);
        let profile = &drawn.points;
        let along = along_profile(profile, axis, sp.closed);
        for (i, ((pair, [ta, tb]), hole)) in profile.windows(2).zip(drawn.tangents.iter().copied()).zip(drawn.holes.iter().copied()).enumerate() {
            let [a, b] = pair else { continue };
            let turn = if hole { -turn } else { turn };
            let ends = along.get(i).copied().unwrap_or_default();
            if ![a.x, a.y, b.x, b.y].iter().all(|v| v.is_finite() && v.abs() <= 1e8) {
                return Err("Revolve profile contains invalid coordinates".into());
            }
            for j in 0..steps {
                let [v0, v1, v2, v3] = [vertex(*a, j), vertex(*b, j), vertex(*b, j + 1), vertex(*a, j + 1)];
                let first = (i == 0).then(|| rings.first().and_then(Option::as_ref).and_then(|r| r.arcs.get(j))).flatten();
                let last = (i + 2 == profile.len()).then(|| rings.last().and_then(Option::as_ref).and_then(|r| r.arcs.get(j))).flatten();
                // The surface the face lies on and where its corners lie there laid out flat, and
                // whether the face shows its outside: the edge's outward normal swept to the middle
                // of the step.
                let on_surface = match &on_runs {
                    Some(layout) => layout.corners(i, [*a, *b], axis, run_angle(j)),
                    None => (surface_contour == Some(contour)).then(|| (0, surface_corners(*a, *b, axis, ends, surface_angle(j)))),
                };
                let outward = {
                    let (dr, dy) = ((b.x - a.x) * turn, (b.y - a.y) * turn);
                    let (s, c) = (sweep * (j as f64 + 0.5) / steps as f64).sin_cos();
                    let n = o.rotate(V3(dy * c, -dr, dy * s));
                    let middle = [v0, v1, v2, v3].iter().fold(V3::default(), |m, v| V3(m.0 + v.0 / 4.0, m.1 + v.1 / 4.0, m.2 + v.2 / 4.0));
                    let toward = eye.map_or(V3(0.0, 0.0, 1.0), |e| V3(-middle.0, -middle.1, e - middle.2));
                    n.dot(toward) > 0.0
                };
                let projected = |vertices: &[V3], normals: Option<&[V3]>, edges: &[(usize, &caps::RingArc, bool)], uv: &[usize]| {
                    let mut face = project_face(vertices, normals, o, Point::new(axis, center_y), eye, light)?;
                    if let Some(face) = &mut face {
                        let page = face.points.clone();
                        caps::curve_edges(face, edges);
                        if let Some((surface, corners)) = on_surface {
                            let uv = uv.iter().filter_map(|k| corners.get(*k).copied()).collect();
                            face.surface = Some(SurfaceCell { surface, page, uv, outward });
                        }
                    }
                    Ok::<_, String>(face)
                };
                if smooth {
                    let [n0, n1, n2, n3] = [normal(ta, j), normal(tb, j), normal(tb, j + 1), normal(ta, j + 1)];
                    let last: Vec<_> = last.map(|arc| (1, arc, false)).into_iter().collect();
                    let first: Vec<_> = first.map(|arc| (2, arc, true)).into_iter().collect();
                    emit(projected(&[v0, v1, v2], Some(&[n0, n1, n2]), &last, &[0, 1, 2])?, 1)?;
                    emit(projected(&[v0, v2, v3], Some(&[n0, n2, n3]), &first, &[0, 2, 3])?, 1)?;
                } else {
                    let edges: Vec<_> = last.map(|arc| (1, arc, false)).into_iter().chain(first.map(|arc| (3, arc, true))).collect();
                    emit(projected(&[v0, v1, v2, v3], None, &edges, &[0, 1, 2, 3])?, 1)?;
                }
            }
        }
        for (index, ring) in rings.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|r| (i, r))) {
            if let Some((_, outward)) = cap_outward(profile, index, center_y) {
                // Keep the original tessellation work budget, even though each cap
                // now produces only one curved vector face.
                emit(ring.face(bounds, o, light, outward)?, steps)?;
            }
        }
    }
    cuts.close(&at, (rule, axis), (draw, &mut mesh, &mut lost), kept_face_limit, eye, light)?.into_iter().try_for_each(|face| emit(Some(face), 1))?;
    budget.points += count;
    budget.faces += mesh_cost;
    if let Some(kept) = mesh {
        budget.kept_points += kept_count;
        budget.kept_faces += kept.len();
    }
    faces.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    Ok((faces, lost))
}

#[cfg(test)]
mod tests;
