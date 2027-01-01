//! Extrude & Bevel, Inflate, Rotate, Extrude & Bevel (Classic) and Rotate (Classic) as live, shaded vector art,
//! shared by the canvas and every exporter. Like Revolve, the source path stays editable and the effect draws its 3D faces.
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use craft_geom::kurbo::{Line, ParamCurve, ParamCurveDeriv, Shape};
use craft_geom::{BezPath, FillRule, PathData, Point, Rect, Vec2};
use craft_pathops::BoolOp;
use serde_json::Value;
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeId, NodeKind, OpacityMask, cancel};
use vectorcraft_three_d::{
    Bevel, BevelProfile, BevelShape, DepthPlane, Extrude, FaceMap, Facet, FacetCut, Inflate, MAX_OBJECT_FACES, Mesh, MeshPart, MeshedSolid,
    PlanarFace, SolidFaces, SolidSurface, View, spend_boolean_work, spend_face_work, spend_geometry_work,
};

#[cfg(test)]
use vectorcraft_doc::color::Color;

use crate::util::{flag, num, text};
use crate::{GeomContext, is_geometry};

pub(crate) mod classic;
pub use classic::{CLASSIC_EXTRUDE, CLASSIC_ROTATE, ROTATE_SURFACES, SHADING_COLORS, classic_extrude_options, classic_shading};

pub(crate) mod bent_type;
mod source;
pub use source::{
    any_placed_document, drawn_left_out, graphics_left_out_at, left_out_graphics, left_out_where_drawn, shows_placed_document, solids_leave_out,
    solids_take_graphics, three_d_document,
};
pub(crate) use source::{
    placing_work, resolve, resolve_for, resolves, resolves_live, spend_art_anchors, spend_sliced_anchors, spend_symbol_anchors,
    without_idle_pathfinder,
};

pub(crate) mod graphics;
use graphics::layers::{self, Over, SurfaceArt};
pub use graphics::map_art::{
    MAP_ART, MAP_ART_NOT_TAKEN, MAP_INVISIBLE, MAP_RUNS, MAP_SHADE, MAX_MAP_SURFACE, MAX_MAPS, MAX_RUN_SURFACES, MeshMap, SIDE_STAYS_WHOLE,
    SurfaceMap, maps_runs, surface_maps, takes_map_art, validate as validate_map_art, with_surface_map,
};
use graphics::map_art::{MapArt, MapBudget, MapSource, MeshMaps, SolidEnds, SolidLayout};
pub use graphics::{
    GRAPHICS, GraphicFrame, MAX_GRAPHICS, MappedGraphic, MeshGraphics, SymbolArt, graphic_symbols, mapped_graphics, mesh_graphics_art,
    mesh_graphics_read, missing_symbol, takes_graphics, with_graphic, with_symbol_renamed,
};
pub use graphics::{
    MAX_OFFSET as GRAPHIC_MAX_OFFSET, NOT_TAKEN as GRAPHICS_NOT_TAKEN, SCALE_RANGE as GRAPHIC_SCALE_RANGE, appearance_graphic_symbols,
    fitting as graphic_fitting_scale, graphics_work, rename_appearance_graphic_symbol,
};
pub use vectorcraft_three_d::SurfaceKind;

pub(crate) mod shadow;

pub(crate) mod wireframe;
pub use wireframe::{
    RENDER, RENDER_BACKGROUNDS, RENDER_COLOR_MODELS, RENDER_MODES, RENDER_QUALITIES, RenderSettings, WireStrokes, render_settings, renders_image,
    renders_wireframe, three_d_wireframe_in, three_d_wireframe_with,
};

pub mod rendered;

pub(crate) mod material;
pub use material::MATERIAL;
mod map_cells;
pub use map_cells::{MappedFacets, divide_mapped, mapped_facets, mapped_spare, spend_mapped};
mod material_textures;
mod mesh_paint;
pub use mesh_paint::{MeshPaint, painted_type_path};
mod carried;
use carried::Room;
pub(crate) use carried::{Adrift, object_shapes, own_shape, solid_members, solid_shapes};
mod reach;
mod stroke_gaps;
pub use reach::{MAX_REACH_STEPS, paths_reach};

pub(crate) mod environment;

pub const EXTRUDE: &str = "threeD.extrude";
pub const INFLATE: &str = "threeD.inflate";
pub const ROTATE: &str = "threeD.rotate";
/// The 3D effects this module draws (Revolve has its own).
pub const SOLIDS: [&str; 5] = [EXTRUDE, INFLATE, ROTATE, CLASSIC_EXTRUDE, CLASSIC_ROTATE];

/// Is `id` one of the 3D and Materials effects (Revolve and Revolve (Classic) included)?
pub fn is_three_d(id: &str) -> bool {
    crate::revolve::is_revolve(id) || SOLIDS.contains(&id)
}

/// Is `id` one of the 3D (Classic) effects: Extrude & Bevel (Classic), Revolve (Classic) or Rotate
/// (Classic)?
pub fn is_classic_three_d(id: &str) -> bool {
    id == CLASSIC_EXTRUDE || id == crate::CLASSIC_REVOLVE || id == CLASSIC_ROTATE
}

/// Does 3D effect `id` build solids or surfaces: is it one other than Rotate and Rotate (Classic)?
pub fn is_solid_effect(id: &str) -> bool {
    is_three_d(id) && !is_plane(id)
}

/// Does 3D effect `id` turn the art as a flat plane: Rotate or Rotate (Classic)?
fn is_plane(id: &str) -> bool {
    id == ROTATE || id == CLASSIC_ROTATE
}

/// The 3D and Materials panel's object types and the effect that draws each: (type, effect id).
/// Plane keeps the art flat, which is what Rotate draws.
pub const THREE_D_TYPES: [(&str, &str); 4] = [("plane", ROTATE), ("extrude", EXTRUDE), ("revolve", crate::REVOLVE), ("inflate", INFLATE)];

/// The parameters of 3D effect `to` for an effect `from` with `params`, as switching the object
/// type keeps them: every setting `to` takes keeps its value from `params` (the defaults of `from`
/// under them), each rotation angle wrapped into -180° to 180° when `to` is not Revolve, and the
/// settings only `to` takes start at their defaults. Settings `to` does not take are dropped; a
/// custom bevel's name and points ([`BEVEL_NAME`], [`BEVEL_PROFILE`]) go with `bevel` when `to`
/// takes one.
pub fn three_d_params_as(from: &str, params: &Value, to: &str) -> Value {
    let current = crate::merged_params(from, params);
    let mut out = crate::default_params(to).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    for (key, value) in out.iter_mut() {
        if let Some(v) = current.get(key) {
            value.clone_from(v);
        }
    }
    if out.contains_key("bevel") {
        for key in [BEVEL_NAME, BEVEL_PROFILE] {
            if let Some(v) = current.get(key).filter(|v| !v.is_null()) {
                out.insert(key.into(), v.clone());
            }
        }
    }
    if to != crate::REVOLVE {
        for key in ["rotationX", "rotationY", "rotationZ"] {
            if let Some(a) = out.get(key).and_then(crate::util::read_number).filter(|a| !(-180.0..=180.0).contains(a)) {
                out.insert(key.into(), serde_json::json!((a + 180.0).rem_euclid(360.0) - 180.0));
            }
        }
    }
    // A plane has only a front, and Revolve's graphics go on its side, named the front, so graphics
    // on the back cap and on Extrude & Bevel's side are dropped. Inflate takes graphics on its front
    // and back, so it drops those on the side.
    if (to == ROTATE || to == crate::REVOLVE || to == INFLATE)
        && let Some(Value::Array(list)) = out.get_mut(GRAPHICS)
    {
        let back = to != INFLATE;
        list.retain(|g| {
            let face = g.get("face").and_then(Value::as_str);
            !(back && face == Some(PlanarFace::Back.id())) && face != Some(PlanarFace::Side.id())
        });
    }
    Value::Object(out)
}

fn solid(fx: &[Effect]) -> Option<(usize, &Effect)> {
    fx.iter().enumerate().find(|(_, e)| e.visible && SOLIDS.contains(&e.id.as_str()))
}

/// Does `n` carry a visible Extrude & Bevel, Inflate or Rotate effect?
pub fn has_solid(n: &Node) -> bool {
    solid(&n.appearance.effects).is_some() || n.appearance.items.iter().any(|i| i.visible() && solid(i.effects()).is_some())
}

/// Is Revolve the 3D effect that `n` shows? It is tried before Extrude & Bevel, Inflate and Rotate. On a fill
/// or stroke of an object that is built as a group it draws nothing, and one of those effects on the object
/// itself is shown then.
pub(crate) fn builds_revolve(n: &Node) -> bool {
    let own = &n.appearance.effects;
    own.iter().any(|e| e.visible && crate::is_revolve(&e.id))
        || crate::has_revolve(n) && !(solid(own).is_some() && (is_container(n) || source::needs(n)))
}

/// Does `n` carry a 3D effect that [`three_d_meshes`] builds solids from: a visible Revolve, or
/// else a visible Extrude & Bevel, Inflate or Rotate effect, which on a group or layer must be on
/// the object itself (one on a group's fill or stroke draws nothing to export)? It does not build
/// the solids, so [`three_d_meshes`] can still refuse an object it passes.
pub fn exports_three_d(n: &Node) -> bool {
    let container = is_container(n);
    if builds_revolve(n) {
        !container || n.appearance.effects.iter().any(|e| e.visible && crate::is_revolve(&e.id))
    } else if container {
        solid(&n.appearance.effects).is_some()
    } else {
        has_solid(n)
    }
}

/// Does `n` carry a 3D effect ([`exports_three_d`]) that takes the art `n` shows: nothing in it
/// that can't become a solid, such as an image or a missing symbol, and no more objects than
/// [`MAX_THREE_D_MEMBERS`], the pieces of its gradient meshes counted? `n` draws flat with the
/// effect otherwise, and also when a solid of the art it takes is past the limits, which this does
/// not find out: it builds no solids. The symbols come from `doc`.
pub fn takes_three_d_art(doc: Option<&Document>, n: &Node) -> bool {
    if !exports_three_d(n) {
        return false;
    }
    // Revolve, which draws in place of the other 3D effects, takes the top fill.
    let effects = &n.appearance.effects;
    let revolves = effects.iter().any(|e| e.visible && crate::is_revolve(&e.id));
    let resolved = if revolves { resolve_for(doc, n, "", None) } else { resolve(doc, n, "") };
    resolved.is_ok_and(|shown| {
        if is_container(&shown) {
            // Art drawn as a group builds from an effect on the object itself, not on a fill or stroke.
            (revolves || solid(effects).is_some()) && members(&shown, "").is_ok()
        } else {
            profile(&shown).is_some()
        }
    })
}

/// The Position presets: (id, [rotation X, Y, Z]). Front, Back, Left, Right, Top and Bottom face
/// the art that way; Off-Axis tilts each 20° down and 25° aside (showing the top and right);
/// Isometric lays the art on the left, right, top or bottom plane of an isometric view (the
/// visible axes foreshortened equally: atan(1/√2) ≈ 35.264° and 45°). Our own values, from the
/// geometry of each view.
pub const ROTATION_PRESETS: [(&str, [f64; 3]); 16] = [
    ("front", [0.0, 0.0, 0.0]),
    ("back", [0.0, 180.0, 0.0]),
    ("left", [0.0, 90.0, 0.0]),
    ("right", [0.0, -90.0, 0.0]),
    ("top", [-90.0, 0.0, 0.0]),
    ("bottom", [90.0, 0.0, 0.0]),
    ("offAxisFront", [-21.88, -23.4, 9.06]),
    ("offAxisBack", [-158.12, 23.4, -170.94]),
    ("offAxisLeft", [-40.74, 58.39, -36.26]),
    ("offAxisRight", [-139.26, -58.39, 143.74]),
    ("offAxisTop", [-111.88, -23.4, 9.06]),
    ("offAxisBottom", [68.12, -23.4, 9.06]),
    ("isometricLeft", [-45.0, -ISOMETRIC_TILT, 30.0]),
    ("isometricRight", [-45.0, ISOMETRIC_TILT, -30.0]),
    ("isometricTop", [45.0, -ISOMETRIC_TILT, 30.0]),
    ("isometricBottom", [-45.0, -ISOMETRIC_TILT, -30.0]),
];

/// The tilt of an isometric view in degrees: atan(1/√2), about 35.264°.
pub const ISOMETRIC_TILT: f64 = 35.264_389_682_754_654;

/// The view parameters every 3D effect shares, named as Revolve's.
pub fn view_options(p: &Value) -> View {
    View {
        rotation_x: num(p, "rotationX", ROTATION_PRESETS[6].1[0]),
        rotation_y: num(p, "rotationY", ROTATION_PRESETS[6].1[1]),
        rotation_z: num(p, "rotationZ", ROTATION_PRESETS[6].1[2]),
        perspective: num(p, "perspectiveAngle", 0.0),
        light_rotation: num(p, "lightRotation", vectorcraft_three_d::DEFAULT_LIGHT.0),
        light_height: num(p, "lightHeight", vectorcraft_three_d::DEFAULT_LIGHT.1),
        light_behind: flag(p, "lightBehind", false),
        light_color: crate::lighting::light_color(p),
        lights: crate::lighting::lights(p),
        light_intensity: num(p, "lightIntensity", 80.0) / 100.0,
        light_softness: num(p, "lightSoftness", 0.0) / 100.0,
        ambient: num(p, "ambient", 25.0) / 100.0,
        shade: flag(p, "shade", true),
        material: material::read(p),
        environment: environment::read(p),
    }
}

/// The custom bevel's name parameter: the name the bevels file gave it, kept for the menus.
pub const BEVEL_NAME: &str = "bevelName";
/// The custom bevel's points parameter: `[[across, down], …]`, shares of the bevel's width and
/// height from the cap's edge `[0, 0]` to the side wall `[1, 1]` (a copy of the bevel's path, so
/// the document draws it without the bevels file).
pub const BEVEL_PROFILE: &str = "bevelProfile";

/// The points of `v`, a [`BEVEL_PROFILE`] value; `None` unless it is an array of `[x, y]` number
/// pairs that make a [`BevelProfile`].
fn bevel_profile(v: &Value) -> Option<BevelProfile> {
    let list = v.as_array().filter(|a| a.len() <= BevelProfile::MAX_POINTS)?;
    let pts: Option<Vec<(f64, f64)>> = list
        .iter()
        .map(|pt| match pt.as_array().map(Vec::as_slice) {
            Some([x, y]) => Some((x.as_f64()?, y.as_f64()?)),
            _ => None,
        })
        .collect();
    BevelProfile::new(&pts?)
}

/// The bevel shape of parameters `p`: `bevel` `"none"` (none), a built-in [`BevelShape`] id, or
/// `"custom"` with its points in [`BEVEL_PROFILE`] (none when they do not make a profile).
pub(crate) fn bevel_shape(p: &Value) -> Option<BevelShape> {
    match text(p, "bevel", "none") {
        "custom" => p.get(BEVEL_PROFILE).and_then(bevel_profile).map(BevelShape::Custom),
        id => BevelShape::parse(id),
    }
}

/// Check the custom bevel parameters of `p`: `bevel` `"custom"` needs [`BEVEL_PROFILE`], whose
/// points, when given, must make a profile, and [`BEVEL_NAME`] is a string.
fn validate_bevel(p: &Value) -> Result<(), String> {
    let most = BevelProfile::MAX_POINTS;
    if let Some(v) = p.get(BEVEL_PROFILE)
        && !v.is_null()
        && bevel_profile(v).is_none()
    {
        return Err(format!(
            "{BEVEL_PROFILE} must be 2 to {most} [x, y] points, each share between 0 and 1, from [0, 0] (the cap's edge) to [1, 1] (the side wall)"
        ));
    }
    if text(p, "bevel", "none") == "custom" && p.get(BEVEL_PROFILE).is_none_or(Value::is_null) {
        return Err(format!("bevel custom needs {BEVEL_PROFILE}, the bevel's points"));
    }
    if p.get(BEVEL_NAME).is_some_and(|v| !v.is_string() && !v.is_null()) {
        return Err(format!("{BEVEL_NAME} must be a string"));
    }
    Ok(())
}

/// Extrude & Bevel's parameters. `bevel` is `"none"`, a [`BevelShape`] id, or `"custom"` with
/// its points in [`BEVEL_PROFILE`].
pub fn extrude_options(p: &Value) -> Extrude {
    Extrude {
        depth: num(p, "depth", 50.0),
        twist: num(p, "twist", 0.0),
        taper: num(p, "taper", 100.0) / 100.0,
        cap: flag(p, "cap", true),
        bevel: bevel_shape(p).map(|shape| Bevel {
            shape,
            width: num(p, "bevelWidth", 4.0),
            height: num(p, "bevelHeight", 4.0),
            repeat: num(p, "bevelRepeat", 1.0).clamp(1.0, 32.0) as usize,
            space: num(p, "bevelSpace", 0.0) / 100.0,
            inside: flag(p, "bevelInside", false),
            both_sides: flag(p, "bevelBothSides", false),
        }),
        hidden: false,
        map_surfaces: false,
        map_surface: false,
        upright_holes: 0.0,
    }
}

pub fn inflate_options(p: &Value) -> Inflate {
    Inflate {
        depth: num(p, "depth", 0.0),
        volume: num(p, "volume", 50.0),
        both_sides: flag(p, "bothSides", false),
        twist: num(p, "twist", 0.0),
        taper: num(p, "taper", 100.0) / 100.0,
        cap: flag(p, "cap", true),
        map_surface: false,
    }
}

/// The shape a solid is made from: a path's or a compound path's outline.
pub(crate) fn profile(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, guide: false, clipping: false, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
        }
        // Type extrudes as its glyph outlines and stays type: editing it reshapes the solid (#4715).
        NodeKind::Text(_) => {
            let _paths = crate::reshape::PathShapes::enter();
            let mut subpaths = vec![];
            walk_type_shapes(&crate::outline_text(n)?, &mut |_, p| subpaths.extend(p.subpaths.iter().cloned()));
            (!subpaths.is_empty()).then(|| (PathData::new(subpaths), FillRule::NonZero))
        }
        _ => None,
    }
}

/// Call `each` with the paths of `outlined`, the outlines of type, and their outlines, as they are after
/// the geometry effects on them ([`after_own_effects`]).
fn walk_type_shapes(outlined: &Node, each: &mut dyn FnMut(&Node, &PathData)) {
    outlined.walk(&mut |c| {
        if c.path_data().is_some() {
            after_own_effects(c).walk(&mut |c| {
                if let Some(path) = c.path_data() {
                    each(c, path);
                }
            });
        }
    });
}

/// Path `c`, one of the outlines of type, after its geometry effects, as the canvas draws it: its type
/// path can have effects of its own. Those of its fills and strokes stay on them. A path with a 3D effect
/// stays as it is.
fn after_own_effects(c: &Node) -> Cow<'_, Node> {
    if !crate::has_geometry(&c.appearance.effects) {
        return Cow::Borrowed(c);
    }
    crate::group::in_solid_shapes(|| crate::reshape::own_effects_art(None, c)).map_or(Cow::Borrowed(c), Cow::Owned)
}

/// What a 3D effect paints `n` with: its own fills and strokes, else, for type that has none, the
/// fill and stroke of its first painted run (its characters' colours).
pub(crate) fn solid_paints(n: &Node) -> Vec<AppearanceItem> {
    let own: Vec<AppearanceItem> = n.appearance.items.iter().filter(|i| crate::paints(i)).cloned().collect();
    if !own.is_empty() || !matches!(n.kind, NodeKind::Text(_)) {
        return own;
    }
    let mut runs = vec![];
    if let Some(outlined) = crate::outline_text(n) {
        walk_type_shapes(&outlined, &mut |c, path| {
            if runs.is_empty() && !path.is_empty() {
                runs = c.appearance.items.iter().filter(|i| crate::paints(i)).cloned().collect();
            }
        });
    }
    runs
}

/// [`solid_paints`] with, for each paint, the item of `n` it copies: the item a live-effect plug-in
/// before the paint's own 3D effect is told it sits on. The paints of a type's first run copy no
/// item of `n` and have none.
pub(crate) fn solid_paint_sources(n: &Node) -> (Vec<Option<&AppearanceItem>>, Vec<AppearanceItem>) {
    let own: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| crate::paints(i)).collect();
    if own.is_empty() {
        let paints = solid_paints(n);
        return (vec![None; paints.len()], paints);
    }
    let paints = own.iter().map(|i| (*i).clone()).collect();
    (own.into_iter().map(Some).collect(), paints)
}

/// Type `n` as the one path that a 3D effect takes from it: every outline of the type ([`profile`]),
/// painted with its [`solid_paints`], whose gradients without a place are placed on the box that they
/// fit on the type ([`mesh_paint::type_box`]). The meshes of the solids show the freeform gradients of type
/// in perspective in one color each ([`vectorcraft_doc::NodeExtras::mesh_one_color`]), as those of the type
/// itself do ([`mesh_paint::settled`]). `None` for other objects and type without outlines.
pub(crate) fn type_as_path(n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let (path, rule) = profile(n)?;
    let mut look = Appearance { items: solid_paints(n), ..Default::default() };
    if look.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_))) {
        look.pin_gradients(mesh_paint::type_box(n, t));
    }
    let mut shape = crate::group::shape_node(n.id, path, rule, look);
    if n.projection().is_some() {
        shape.extras_mut().mesh_one_color = [false, true, false];
    }
    Some(shape)
}

/// The faces effect `id` with parameters `p` builds from `path` about `bounds`, with every hole
/// beveled.
fn facets(id: &str, path: &PathData, rule: FillRule, bounds: Rect, p: &Value) -> Result<Vec<Facet>, String> {
    part_facets(id, path, rule, bounds, p, 0.0)
}

/// [`facets`] of one of the [`solid_parts`], whose holes narrower than `upright_holes` stay
/// straight ([`Extrude::upright_holes`]).
fn part_facets(id: &str, path: &PathData, rule: FillRule, bounds: Rect, p: &Value, upright_holes: f64) -> Result<Vec<Facet>, String> {
    #[cfg(test)]
    if !is_plane(id) {
        SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + 1));
    }
    let view = view_options(p);
    match id {
        EXTRUDE => vectorcraft_three_d::extrude(path, rule, bounds, Extrude { upright_holes, ..extrude_options(p) }, view),
        CLASSIC_EXTRUDE => vectorcraft_three_d::extrude(path, rule, bounds, Extrude { upright_holes, ..classic_extrude_options(p) }, view),
        INFLATE => vectorcraft_three_d::inflate(path, rule, bounds, inflate_options(p), view),
        _ => vectorcraft_three_d::plane(path, rule, bounds, view),
    }
}

/// [`part_facets`] of Extrude & Bevel with parameters `p`, with the pieces of the side of its longest
/// contour carrying where they lie on it unrolled ([`Facet::surface`]), for its side's graphics.
fn side_facets(path: &PathData, rule: FillRule, bounds: Rect, p: &Value, upright_holes: f64) -> Result<Vec<Facet>, String> {
    #[cfg(test)]
    SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + 1));
    vectorcraft_three_d::extrude(path, rule, bounds, Extrude { map_surface: true, upright_holes, ..extrude_options(p) }, view_options(p))
}

/// [`side_facets`], and with `cast` the faces the solid's shadow is cast from, from the same build
/// ([`facets_and_faces`]).
fn side_facets_and_faces(path: &PathData, rule: FillRule, bounds: Rect, p: &Value, cast: bool, upright_holes: f64) -> Result<CastingSolid, String> {
    if !cast {
        return side_facets(path, rule, bounds, p, upright_holes).map(|f| (f, None));
    }
    #[cfg(test)]
    SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + 1));
    let options = Extrude { map_surface: true, upright_holes, ..extrude_options(p) };
    vectorcraft_three_d::extrude_shadowed(path, rule, bounds, options, view_options(p)).map(|(f, faces)| (f, Some(faces)))
}

/// The part of `parts` ([`solid_parts`]) whose solid takes the graphics on Extrude & Bevel's side,
/// with parameters `p` and built about `bounds`: the first of those with the longest outline
/// ([`vectorcraft_three_d::extrude_side_size`]). `None` when the effect `id` is not Extrude & Bevel
/// or has no graphic on its side, or when no part has a side.
fn side_carrier(id: &str, p: &Value, parts: &[Part<'_>], bounds: Rect) -> Option<usize> {
    if id != EXTRUDE || !mapped_graphics(p).iter().any(|g| g.face == PlanarFace::Side) {
        return None;
    }
    let options = extrude_options(p);
    parts
        .iter()
        .enumerate()
        .filter_map(|(k, (_, _, area, rule, _, _, upright_holes))| {
            let options = Extrude { upright_holes: *upright_holes, ..options };
            vectorcraft_three_d::extrude_side_size(area, *rule, bounds, options).map(|(w, ..)| (k, w))
        })
        .fold(None, |best: Option<(usize, f64)>, (k, w)| if best.is_some_and(|(_, top)| top >= w) { best } else { Some((k, w)) })
        .map(|(k, _)| k)
}

/// The size of Extrude & Bevel's side unrolled for the graphics on it: the side of the part of
/// `shapes` that [`side_carrier`] picks, with parameters `p`, as wide as the part of it about x = 0
/// that does not reach its cut and as tall as the length across its bevels and walls.
fn side_size(p: &Value, shapes: &[Profile]) -> Option<(f64, f64)> {
    let (parts, bounds) = beveled_parts(EXTRUDE, p, shapes, union_bounds(shapes)?);
    let options = extrude_options(p);
    parts
        .iter()
        .filter_map(|(_, _, area, rule, _, _, upright_holes)| {
            let options = Extrude { upright_holes: *upright_holes, ..options };
            vectorcraft_three_d::extrude_side_size(area, *rule, bounds, options)
        })
        .fold(None, |best: Option<(f64, f64, f64)>, size| if best.is_some_and(|top| top.0 >= size.0) { best } else { Some(size) })
        .map(|(_, height, span)| (span, height))
}

/// [`part_facets`], and with `cast` for Extrude & Bevel or Rotate the faces the solid's shadow is
/// cast from, from the same build. Inflate's solids are built together ([`built_solids_cast`]), and
/// the classic effects cast no shadow: they keep no faces.
fn facets_and_faces(
    id: &str,
    path: &PathData,
    rule: FillRule,
    bounds: Rect,
    p: &Value,
    cast: bool,
    upright_holes: f64,
) -> Result<(Vec<Facet>, Option<SolidFaces>), String> {
    let view = view_options(p);
    #[cfg(test)]
    if cast && id == EXTRUDE {
        SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + 1));
    }
    let built = match id {
        EXTRUDE if cast => vectorcraft_three_d::extrude_shadowed(path, rule, bounds, Extrude { upright_holes, ..extrude_options(p) }, view),
        ROTATE if cast => vectorcraft_three_d::plane_shadowed(path, rule, bounds, view),
        _ => return part_facets(id, path, rule, bounds, p, upright_holes).map(|f| (f, None)),
    };
    built.map(|(f, faces)| (f, Some(faces)))
}

/// Check solid `id`'s parameter values `p` alone: the part of [`validate_solid`] that does not
/// need the object.
fn validate_solid_params(id: &str, p: &Value) -> Result<(), String> {
    if id == CLASSIC_EXTRUDE {
        classic::validate(p)?;
    }
    if id == CLASSIC_ROTATE {
        classic::validate_rotate(p)?;
    }
    crate::lighting::validate(p)?;
    shadow::validate(p)?;
    environment::validate(p)?;
    graphics::validate(id, p)?;
    wireframe::validate_render(id, p)?;
    material::validate(id, p)?;
    if let Some(v) = p.get("bevel")
        && !v.as_str().is_some_and(|s| s == "none" || s == "custom" || BevelShape::parse(s).is_some())
    {
        let names: Vec<_> = BevelShape::ALL.iter().map(|b| b.id()).collect();
        return Err(format!("bevel must be none or one of {}, or custom with {BEVEL_PROFILE}", names.join(", ")));
    }
    validate_bevel(p)
}

/// The name an error gives 3D effect `id`.
pub(crate) fn label_of(id: &str) -> &'static str {
    crate::effect_info(id).map_or("This effect", |e| e.label.trim_end_matches('…'))
}

/// The label of the 3D effect that builds the art of `n`: its first visible Revolve with `revolves`, else its
/// first visible Extrude & Bevel, Inflate or Rotate. The object's own effects come before those of its fills
/// and strokes.
fn built_label(n: &Node, revolves: bool) -> &'static str {
    let rows = n.appearance.items.iter().filter(|i| i.visible()).flat_map(AppearanceItem::effects);
    let builds = |e: &&Effect| e.visible && is_three_d(&e.id) && crate::is_revolve(&e.id) == revolves;
    n.appearance.effects.iter().chain(rows).find(builds).map_or("This effect", |e| label_of(&e.id))
}

/// Validate before a command changes the document; the evaluator bounds loaded files too.
pub fn validate_solid(n: &Node, id: &str, p: &Value) -> Result<(), String> {
    validate_solid_in(None, n, id, p)
}

/// [`validate_solid`] with the symbols of `doc`: a symbol instance, a live object and a clipping
/// group build from the art they show ([`resolve`]).
pub fn validate_solid_in(doc: Option<&Document>, n: &Node, id: &str, p: &Value) -> Result<(), String> {
    validate_solid_for(doc, n, id, p, (None, None))
}

/// [`validate_solid_in`] for the effect at `(item, index)`: index `index` of the effects of the
/// object (`item` `None`) or of its appearance item `item`, whose shadow is cast by that item's
/// solid alone. The index is the effects' length for a new effect. The solids are checked as
/// [`solid_art_in`] draws them: from the shapes after the geometry effects before the 3D effect.
/// On the object (or group) with `index` `None`, that effect is its first visible Extrude & Bevel,
/// Inflate or Rotate, as drawn, or a new one after its other effects when it has none.
fn validate_solid_for(doc: Option<&Document>, n: &Node, id: &str, p: &Value, at: (Option<usize>, Option<usize>)) -> Result<(), String> {
    validate_solid_params(id, p)?;
    // In wireframe mode the edges are drawn with no graphics, and their art is not checked.
    let mut symbols = SymbolArt::new(doc);
    if doc.is_some() && !wireframe::wireframe_params(id, p) {
        graphics::validate_symbols(&mut symbols, p)?;
    }
    let label = label_of(id);
    let resolved = match at.0 {
        Some(_) => source::resolve_for_item(doc, n, label, (id, p)),
        None => source::resolve_for(doc, n, label, Some((id, p))),
    };
    let n = &*resolved?;
    let effects = &n.appearance.effects;
    let index = match at {
        (None, Some(index)) => index,
        _ => solid(effects).map_or(effects.len(), |(index, _)| index),
    };
    let before = effects.get(..index).unwrap_or(effects);
    if is_container(n) {
        let shapes = solid_members(n, label, before, (id, p))?;
        let b = union_bounds(&shapes).ok_or_else(|| format!("{label} requires a group holding a shape with at least two anchors"))?;
        check_profiles(id, p, &shapes, b)?;
        check_solids(id, p, &shapes)?;
        check_mapped_graphics(&mut symbols, n, id, p, &shapes)?;
        return check_membrane_graphics(&mut symbols, n, id, p, &shapes);
    }
    let (path, rule) = object_profile(n, label)?;
    let anchors = || format!("{label} requires a shape with at least two anchors");
    path.bounds().ok_or_else(anchors)?;
    // With its shadow on, the shadow of the object's solids (or of the item's) must fit too.
    let shapes: Vec<Profile> = match at.0.and_then(|i| Some((n.appearance.items.get(i)?, at.1.unwrap_or(usize::MAX)))) {
        Some((item, index)) => {
            let own = own_shape(n, path, rule, vec![item.clone()]);
            let before = item.effects().get(..index).unwrap_or(item.effects());
            own.and_then(|own| own.item(own.shape.items.first()?, item, before)).into_iter().collect()
        }
        None => solid_shapes(n, (path, rule), solid_paints(n), before, (id, p)),
    };
    let b = union_bounds(&shapes).ok_or_else(anchors)?;
    check_profiles(id, p, &shapes, b)?;
    check_solids(id, p, &shapes)?;
    check_mapped_graphics(&mut symbols, n, id, p, &shapes)?;
    check_membrane_graphics(&mut symbols, n, id, p, &shapes)
}

/// Does 3D effect `id` with parameters `p` cast a shadow: is it Extrude & Bevel, Inflate or Rotate
/// with Shadows on, shaded? In wireframe mode no shadow is drawn, and none is checked.
fn casts_shadow(id: &str, p: &Value) -> bool {
    !is_classic_three_d(id) && shadow::options(p).is_some() && !wireframe::wireframe_params(id, p)
}

/// Does `item` of a shape with opacity `member` paint anything, and so cast a shadow?
fn visible(item: &AppearanceItem, member: f32) -> bool {
    paint_of(item, member).1 > 0.0
}

/// An error when the graphics of Inflate `id` with parameters `p`, with the symbols of `doc`, are
/// past their limits on the front and puffed back of the solids of `shapes`: their art, or the
/// parts they draw on its pieces ([`graphics::surface_art`]), or when the solids can't be built
/// with their pieces carrying the graphics. They are built as the art builds them
/// ([`surfaces_with`]). Without `doc` nothing is drawn, and nothing is checked. In wireframe mode no
/// graphics are drawn, and none are checked.
fn check_membrane_graphics(symbols: &mut SymbolArt<'_>, n: &Node, id: &str, p: &Value, shapes: &[Profile]) -> Result<(), String> {
    if symbols.document().is_none() {
        return Ok(());
    }
    if id != INFLATE || wireframe::wireframe_params(id, p) || mapped_graphics(p).is_empty() {
        return Ok(());
    }
    for face in [PlanarFace::Front, PlanarFace::Back] {
        graphics::validate_surface_symbols(symbols, p, face)?;
    }
    let fx = Effect { id: id.into(), params: p.clone(), visible: true };
    let mut dropped = false;
    // Art that can't be built with the graphics draws without them.
    let built = surfaces_with(symbols, n, &fx, shapes, false, true, &mut dropped);
    if dropped || built.is_none() {
        return Err(graphics_refusal(built.is_some()));
    }
    Ok(())
}

/// Why graphics that the surfaces leave out are refused: the art of their symbols is past the
/// limits, or with `built` false, the surfaces under them are, whatever the symbols hold.
fn graphics_refusal(built: bool) -> String {
    if built { "The graphics are too complex: simplify the symbols' art".into() } else { vectorcraft_three_d::TOO_COMPLEX_SOLID.into() }
}

/// Check mapped graphics using the same placements the renderer produces. The front and back
/// caps can draw separate copies for groups of solids with different opacity or blending modes.
/// Extrude & Bevel also checks the pieces cut to carry graphics on its side. Classic Map Art
/// checks its unrolled walls and bevels, and the art that all its maps draw together.
fn check_mapped_graphics(symbols: &mut SymbolArt<'_>, n: &Node, id: &str, p: &Value, shapes: &[Profile]) -> Result<(), String> {
    if symbols.document().is_none() || wireframe::wireframe_params(id, p) {
        return Ok(());
    }
    if id == CLASSIC_EXTRUDE && !surface_maps(p).is_empty() {
        let Some(b) = union_bounds(shapes) else { return Ok(()) };
        let (parts, bounds) = beveled_parts(id, p, shapes, b);
        let options = vectorcraft_three_d::Extrude { map_surfaces: true, ..classic_extrude_options(p) };
        let unrolled: Vec<Option<Point>> = parts
            .iter()
            .flat_map(|(_, _, area, rule, _, _, upright_holes)| {
                let options = Extrude { upright_holes: *upright_holes, ..options };
                vectorcraft_three_d::extrude_surfaces(area, *rule, bounds, options).unwrap_or_default()
            })
            .map(|s| (!matches!(s.kind, SurfaceKind::End(_))).then(|| graphics::map_art::flat_center(&s)))
            .collect();
        graphics::validate_unrolled_symbols(symbols, p, &|surface| surface.checked_sub(1).and_then(|k| unrolled.get(k).copied().flatten()))?;
        // The art of all the maps is drawn once: together it can be past limits that each map fits.
        let fx = Effect { id: id.into(), params: p.clone(), visible: true };
        let mut dropped = false;
        let built = surfaces_with(symbols, n, &fx, shapes, false, false, &mut dropped);
        return if dropped && built.is_some() {
            Err("The mapped art is too complex for this surface: simplify the symbols' art".into())
        } else {
            Ok(())
        };
    }
    if !matches!(id, EXTRUDE | ROTATE) {
        return Ok(());
    }
    let graphics = mapped_graphics(p);
    let mut side = false;
    if id == EXTRUDE && graphics.iter().any(|g| g.face == PlanarFace::Side) {
        let Some(b) = union_bounds(shapes) else { return Ok(()) };
        let (parts, bounds) = beveled_parts(id, p, shapes, b);
        side = side_carrier(id, p, &parts, bounds).is_some();
        if side {
            graphics::validate_surface_symbols(symbols, p, PlanarFace::Side)?;
        }
    }
    if !side && !graphics.iter().any(|g| matches!(g.face, PlanarFace::Front | PlanarFace::Back)) {
        return Ok(());
    }
    let fx = Effect { id: id.into(), params: p.clone(), visible: true };
    let mut dropped = false;
    let built = surfaces_with(symbols, n, &fx, shapes, false, false, &mut dropped);
    // A profile with no painted solid has no caps to validate. A side carrier, if there is one,
    // still has to build the pieces that carry its graphics.
    if dropped || side && built.is_none() {
        return Err(graphics_refusal(built.is_some()));
    }
    Ok(())
}

/// Do the solids 3D effect `id` with parameters `p` builds from the profiles of `shapes` about `b`
/// build? Only the profiles no solid of [`check_solids`] is built from are built here: for Rotate
/// every shape's, except with its shadow cast that of a shape with a visible fill, whose plane is
/// the fill's; for Extrude & Bevel and Inflate the profile of a shape with no fill, whose solids
/// are its strokes' outlines or none. A filled shape's profile is its fill's solid, which
/// [`check_solids`] builds once, about the bounds the effect draws it about.
fn check_profiles(id: &str, p: &Value, shapes: &[Profile], b: Rect) -> Result<(), String> {
    let cast = casts_shadow(id, p);
    let fill = |s: &Profile| s.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)) && (!is_plane(id) || visible(i, s.opacity)));
    shapes.iter().filter(|s| if is_plane(id) { !(cast && fill(s)) } else { !fill(s) }).try_for_each(|s| facets(id, &s.path, s.rule, b, p).map(|_| ()))
}

/// Do the solids 3D effect `id` with parameters `p` builds from the fills and strokes of `shapes`
/// fit, each on its own and all of them together ([`built_solids`]), and with its shadow cast, does
/// the shadow fit? The shadow is cast from the faces those same builds kept ([`cast_built`]), as
/// [`art_for`] casts it: Extrude & Bevel and Inflate build each solid once, and Rotate builds the
/// plane of each visible fill and stroke once. Rotate's planes are not counted, and without its
/// shadow Rotate builds no plane here.
fn check_solids(id: &str, p: &Value, shapes: &[Profile]) -> Result<(), String> {
    let Some(b) = union_bounds(shapes) else { return Ok(()) };
    let cast = casts_shadow(id, p);
    if is_plane(id) {
        if !cast {
            return Ok(());
        }
        let mut built = vec![];
        for s in shapes {
            for item in &s.items {
                if !visible(item, s.opacity) {
                    built.push(None);
                    continue;
                }
                let (area, rule) = region(&s.path, s.rule, item);
                #[cfg(test)]
                SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
                built.push(facets_and_faces(ROTATE, &area, rule, b, p, true, 0.0)?.1);
            }
        }
        return cast_built(id, p, shapes, built).map(|_| ());
    }
    let (parts, bounds) = beveled_parts(id, p, shapes, b);
    if !cast {
        return built_solids(id, p, &parts, bounds, object_face_limit()).try_for_each(|r| r.map(|_| ()));
    }
    let built = built_solids_cast(id, p, &parts, bounds, object_face_limit(), true, false, None)
        .map(|r| r.map(|solid| solid.and_then(|(_, faces)| faces)))
        .collect::<Result<Vec<_>, String>>()?;
    cast_built(id, p, shapes, built).map(|_| ())
}

/// [`profile`], or the error a command reports for object `n`: type with no outlines to build from
/// (empty, or only spaces) is a shape without anchors, an image is traced first, and any other
/// object is the wrong kind.
pub(crate) fn object_profile(n: &Node, label: &str) -> Result<(PathData, FillRule), String> {
    profile(n).ok_or_else(|| match n.kind {
        NodeKind::Text(_) => format!("{label} requires a shape with at least two anchors"),
        NodeKind::Image(_) => source::image_refusal(label),
        _ => format!(
            "{label} currently requires a path, compound path, type, group, blend, envelope, repeat, gradient mesh, Intertwine, placed document or symbol instance. Expand other objects first."
        ),
    })
}

/// A group in a 3D effect's group, or a member of it, whose opacity is below 100%, whose blending
/// mode is not Normal, that has an opacity mask, or that sampling excludes from generated paint.
/// The members of one group share its `key`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Scope {
    pub(crate) key: usize,
    pub(crate) exclude_effect_paint: bool,
    pub(crate) opacity: f32,
    pub(crate) blend: BlendMode,
    /// The object's opacity mask, unless it has none or it is disabled. The mask art is in
    /// document coordinates, as the solids' faces are.
    pub(crate) mask: Option<Arc<OpacityMask>>,
}

impl Scope {
    /// The scope of `n` with key `key`, or `None` when `n` is opaque, blends normally and has no
    /// opacity mask or sampling exclusion that applies.
    fn of(n: &Node, key: usize) -> Option<Self> {
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled);
        (n.opacity < 1.0 || n.blend != BlendMode::Normal || mask.is_some() || n.extras().exclude_effect_paint).then(|| Scope {
            key,
            exclude_effect_paint: n.extras().exclude_effect_paint,
            opacity: n.opacity,
            blend: n.blend,
            mask: mask.map(|m| Arc::new(m.clone())),
        })
    }

    /// A group of `children` with id `id` and this scope's transparency and sampling exclusion.
    pub(crate) fn group(&self, id: NodeId, children: Vec<Arc<Node>>) -> Node {
        let mut group = Node::group(id, children);
        group.opacity = self.opacity;
        group.blend = self.blend;
        if self.exclude_effect_paint {
            group.extras_mut().exclude_effect_paint = true;
        }
        if let Some(mask) = &self.mask {
            group.extras_mut().mask = Some(Box::new((**mask).clone()));
        }
        group
    }
}

/// Does `scope` draw its members' faces other than plainly: does it have an opacity mask or a
/// blending mode other than Normal?
fn composites(scope: &Scope) -> bool {
    scope.mask.is_some() || scope.blend != BlendMode::Normal
}

/// `surfaces`, each with the scopes of the member it was built from, in groups with the opacity
/// masks and blending modes of those scopes, so each applies to the faces of the members it holds.
/// The members' opacity is already in their paint ([`Profile::opacity`]), so these groups are
/// opaque.
fn masked(id: NodeId, surfaces: Vec<(&[Scope], Arc<Node>)>) -> Vec<Arc<Node>> {
    let masks: Vec<(Vec<Scope>, Arc<Node>)> = surfaces
        .into_iter()
        .map(|(scopes, s)| {
            let masks = scopes.iter().filter(|s| composites(s)).map(|s| Scope { opacity: 1.0, ..s.clone() }).collect();
            (masks, s)
        })
        .collect();
    crate::revolve::scoped(id, masks.iter().map(|(scopes, s)| (scopes.as_slice(), s.clone())).collect(), 0)
}

/// Does any of `shapes` sit in a scope with an opacity mask or a blending mode other than Normal?
pub(crate) fn has_masks(shapes: &[Profile]) -> bool {
    profiles_have_masks(shapes.iter())
}

/// Does any profile sit in a scope with an opacity mask or a blending mode other than Normal?
pub(crate) fn profiles_have_masks<'a>(mut shapes: impl Iterator<Item = &'a Profile>) -> bool {
    shapes.any(|s| s.scopes.iter().any(composites))
}

/// One shape a solid is built from: its outline and fill rule, the fills and strokes that paint
/// it, and the opacity of the objects it is in multiplied together (1 for the object with the
/// effect itself). `scopes` lists those objects with transparency or an opacity mask of their own
/// ([`Scope`]), from the outermost group down to the member itself (none for the object itself).
/// Group Revolve applies each once, to the surfaces of the members it holds together; the other 3D
/// effects apply each opacity mask that way.
#[derive(Clone)]
pub(crate) struct Profile {
    pub(crate) path: PathData,
    pub(crate) rule: FillRule,
    pub(crate) items: Vec<AppearanceItem>,
    pub(crate) opacity: f32,
    pub(crate) scopes: Vec<Scope>,
    /// The paints of `items` that the geometry effects moved where the outline does not tell.
    pub(crate) adrift: Adrift,
    /// For a piece that a clipping path left of a shape, the paints that its meshes show in one
    /// color ([`vectorcraft_doc::NodeExtras::mesh_one_color`]). The copies of a Transform effect are
    /// shapes of their own for them too, as they are on the canvas.
    pub(crate) one_color: Adrift,
    /// The box its gradients fit where it is not the box of its outline, until a geometry effect
    /// moves them: that of type ([`mesh_paint::type_box`]), and of the shape a clipping path cut the
    /// outline from ([`vectorcraft_doc::NodeExtras::gradient_box`]).
    pub(crate) fit: Option<Rect>,
    /// The type path that [`Self::fit`] is the box of, for type whose painted path gives the solid its
    /// paint ([`mesh_paint::type_frame`]). The geometry effects reshape it on its own, apart from the
    /// letters in the outline. Fitted gradients follow this box through the last reshape.
    pub(crate) frame: Option<PathData>,
    /// Did geometry effects run on its art ([`carried::reshape`]), also where each was left out past the budget?
    pub(crate) reshaped: bool,
    /// For copies in one outline, [`carried::pin_frames`] asks whether an effect that gradients
    /// follow moved the type path with it, or a Transform effect made it one of several shapes.
    pub(crate) moved: bool,
    /// Is it type? Its placed gradients follow the effects that leave those of other objects in
    /// place too, by the box of the outline ([`crate::Carry::of_type`]).
    pub(crate) is_type: bool,
    /// Does its outline have the box of the art that its paints cover on the canvas? Not for a piece that
    /// a clipping path left of a shape, for type with a painted type path, and for the characters of
    /// type in several runs. A freeform gradient on such a shape has no size to spread by once an effect
    /// ran ([`carried::Adrift`]).
    pub(crate) whole_outline: bool,
    /// For a piece that a clipping path left of a shape, the whole art whose outline the gradient of
    /// the piece follows ([`vectorcraft_doc::NodeExtras::gradient_art`]).
    pub(crate) whole: Option<Arc<Node>>,
    /// How many shapes the copies of its object make, itself included. They share the budget of
    /// geometry effects.
    pub(crate) share: usize,
    /// Did a Transform effect make it beside the shape of its object?
    pub(crate) is_copy: bool,
    /// What the Transform effects so far scaled the strokes of its object by, for a Warp or Twist that
    /// measures them. `None` for a member of a group, whose effects measure no strokes.
    pub(crate) stroke_scale: Option<f64>,
    /// Is it the art of an inline graphic of type, which the effects of that type do not measure
    /// ([`carried::reshape`])?
    pub(crate) beside: bool,
}

impl Profile {
    /// The outline `path` of an object of its own, filled under `rule` and painted with `items`.
    pub(crate) fn new(path: PathData, rule: FillRule, items: Vec<AppearanceItem>) -> Self {
        let (adrift, one_color) = (Adrift::default(), Adrift::default());
        Self {
            path,
            rule,
            items,
            opacity: 1.0,
            scopes: vec![],
            adrift,
            one_color,
            fit: None,
            frame: None,
            reshaped: false,
            moved: false,
            is_type: false,
            whole_outline: true,
            whole: None,
            share: 1,
            is_copy: false,
            stroke_scale: Some(1.0),
            beside: false,
        }
    }

    /// The box its gradients fit; `None` for an outline without bounds. It is the box of the outline
    /// once an effect reshaped that, unless it is type, or of the type path that gives the paint
    /// ([`Self::frame`]): a gradient without a place then fits the new outline. The points of a freeform
    /// one spread by the size of [`Self::spread_box`].
    pub(crate) fn gradient_box(&self) -> Option<Rect> {
        self.fit.filter(|_| self.frame.is_some() || self.is_type || !self.adrift.freeform()).or_else(|| self.path.bounds())
    }

    /// The box by whose size the points of its freeform gradients spread: the box its gradients fit, and
    /// for type that geometry effects ran on, which is drawn as outlines, the box of its outline.
    pub(crate) fn spread_box(&self) -> Option<Rect> {
        if self.is_type && self.reshaped && self.whole_outline { self.path.bounds() } else { self.gradient_box() }
    }
}

/// Is `n` a group or layer (a 3D effect on it turns its members about one shared axis)?
pub(crate) fn is_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })
}

/// The bounds of every shape together: the centre a group's members turn about.
pub(crate) fn union_bounds(shapes: &[Profile]) -> Option<Rect> {
    shapes.iter().filter_map(|s| s.path.bounds()).reduce(|a, c| a.union(c))
}

pub use vectorcraft_doc::MAX_THREE_D_MEMBERS;
const MAX_MEMBERS: usize = MAX_THREE_D_MEMBERS;

/// The most triangles the meshes of one 3D effect hold together (about 290 MB of corners and
/// normals): past it the object is too complex to export.
pub(crate) const MAX_MESH_TRIANGLES: usize = 2_000_000;

/// The most facets of solid colors under colored lights that one 3D effect draws as faces of their
/// own, to go in one order with other solids' faces. Each such face is about 16 nodes, a composite
/// of a whole surface about 6 per facet, so at this count the faces hold about as many nodes as the
/// composites do at the paint-copy allowance. Past it those solids draw as one composite each.
const MAX_FACE_COMPOSITES: usize = 30_720;

/// The shapes Revolve on group or layer `n` builds its solids from ([`solid_members`] for the
/// other 3D effects): every visible path,
/// compound path and type in it (after [`resolve`] gives it the art of its symbol instances, live
/// objects, clipping groups and inline graphics), at any depth of its groups, each through its own
/// geometry effects, then those of each group it is in (on that group's members together), and painted
/// with its own fills and strokes. Like the effect on a group in the
/// reference app, they turn about one shared axis (the centre of their bounds together) rather
/// than each about its own. The original shapes of a Shaper group, its first member, are not drawn
/// and take no part. The copies of a Transform effect whose gradients or patterns differ are shapes
/// of their own ([`carried::reshape`]). Frame gradients stay fitted for [`reshape_members`].
/// An error names what the group holds that can't become a solid.
pub(crate) fn members(n: &Node, label: &str) -> Result<Vec<Profile>, String> {
    members_apart(n, label, Room::of(n, crate::REVOLVE))
}

/// [`members`] for the 3D effect of `room`, whose copies stay apart up to its shapes for each
/// Transform effect.
fn members_apart(n: &Node, label: &str, room: Room) -> Result<Vec<Profile>, String> {
    struct Walk<'a> {
        label: &'a str,
        room: Room,
        out: Vec<Profile>,
        /// The objects in `out`, whatever their copies.
        objects: usize,
        keys: usize,
    }
    impl Walk<'_> {
        /// The room of the next Transform effect with copies: they stay one outline once `out` would
        /// pass [`MAX_MEMBERS`] with them.
        fn room(&self) -> Room {
            Room { most: self.room.most.min(MAX_MEMBERS.saturating_sub(self.out.len())), ..self.room }
        }
    }
    fn walk(n: &Node, opacity: f32, scopes: &[Scope], w: &mut Walk) -> Result<(), String> {
        let label = w.label;
        let letters = carried::letters_beside_graphics(n);
        // The original shapes of a Shaper group are not drawn, so they make no solid.
        for c in n.editing_children() {
            if !c.visible || c.is_guide() {
                continue;
            }
            let opacity = opacity * c.opacity;
            let mut scopes = scopes.to_vec();
            if let Some(scope) = Scope::of(c, w.keys + 1) {
                w.keys += 1;
                scopes.push(scope);
            }
            if is_container(c) {
                let first = w.out.len();
                walk(c, opacity, &scopes, w)?;
                // The group's own geometry effects reshape its members together, as it is drawn.
                // The shapes they make take the place of those members.
                let mut shapes = w.out.split_off(first);
                carried::reshape(&c.appearance.effects, &mut shapes, &GeomContext::of(c), w.room());
                carried::onto_plane(c, &mut shapes);
                let beside = c.extras().inline_art;
                shapes.iter_mut().for_each(|s| (s.beside, s.stroke_scale) = (beside, None));
                w.out.append(&mut shapes);
                continue;
            }
            let Some((path, rule)) = profile(c) else {
                let what = match &c.kind {
                    NodeKind::Image(_) => return Err(source::image_refusal(label)),
                    // Type that holds inline graphics and no letters.
                    NodeKind::Text(t) if t.runs.iter().any(|run| run.inline.is_some()) => continue,
                    NodeKind::Path { clipping: true, .. } => "clipping paths",
                    _ => "other objects",
                };
                return Err(format!(
                    "{label} on a group needs paths, compound paths, type, groups, clipping groups, blends, envelopes, repeats, gradient meshes, Intertwine groups, placed documents and symbol instances: release or expand its {what} first."
                ));
            };
            if w.objects >= MAX_MEMBERS {
                return Err(format!("{label} on a group takes at most {MAX_MEMBERS} objects"));
            }
            let mut shapes = vec![Profile { opacity, scopes, ..carried::profile_of(c, path, rule, solid_paints(c)) }];
            carried::reshape(&c.appearance.effects, &mut shapes, &GeomContext::of(c), w.room());
            // The group of letters and inline graphics has the effects of the type, which measure its
            // strokes, and goes on its plane after them.
            if !letters.is_some_and(|letters| std::ptr::eq(letters, &**c)) {
                carried::onto_plane(c, &mut shapes);
                // The effects of the groups around it measure no strokes, as on flat art: `strokeBounds`
                // takes in the strokes of a path under its own effects alone.
                shapes.iter_mut().for_each(|s| s.stroke_scale = None);
            }
            if union_bounds(&shapes).is_some() {
                w.objects += 1;
                w.out.append(&mut shapes);
            }
        }
        Ok(())
    }
    let build = |room| -> Result<Vec<Profile>, String> {
        let mut w = Walk { label, room, out: vec![], objects: 0, keys: 0 };
        walk(n, 1.0, &[], &mut w)?;
        Ok(w.out)
    };
    // The objects after separate copies can take the shapes past the limit: the copies of each are
    // one outline then.
    carried::apart_or_whole(room, build, |made| made.as_ref().is_ok_and(|shapes| shapes.len() > MAX_MEMBERS))
}

/// Can 3D effect `id` (Revolve included, [`is_three_d`]) with parameters `p` draw `n`? Checked
/// before a command changes the document: Revolve by [`crate::validate_revolve`], the others by
/// [`validate_solid`].
pub fn validate_three_d(n: &Node, id: &str, p: &Value) -> Result<(), String> {
    validate_three_d_in(None, n, id, p)
}

/// [`validate_three_d`] with the symbols of `doc` ([`validate_solid_in`]).
pub fn validate_three_d_in(doc: Option<&Document>, n: &Node, id: &str, p: &Value) -> Result<(), String> {
    graphics::validate(id, p)?;
    if crate::revolve::is_revolve(id) { crate::revolve::validate_in(doc, n, id, p) } else { validate_solid_in(doc, n, id, p) }
}

/// [`validate_three_d`] for an effect at `(item, index)`: index `index` of the effects of
/// appearance item `item` of `n`, or of the object itself when `item` is `None` (the effects'
/// length for a new effect). An Extrude & Bevel, Inflate or Rotate is checked on the shapes after
/// the geometry effects before that index. A Revolve on a fill or stroke is checked in that item's
/// paint, after the item's geometry effects before it, together with the object's other items that
/// carry a Revolve. A group's or layer's fills and strokes take no 3D effect: only the group's own
/// effect draws.
pub fn validate_three_d_at(n: &Node, id: &str, p: &Value, at: (Option<usize>, usize)) -> Result<(), String> {
    validate_three_d_at_in(None, n, id, p, at)
}

/// [`validate_three_d_at`] with the symbols of `doc` ([`validate_solid_in`]). A symbol instance, a
/// live object and a clipping group take a 3D effect as groups do: on the object itself.
pub fn validate_three_d_at_in(doc: Option<&Document>, n: &Node, id: &str, p: &Value, at: (Option<usize>, usize)) -> Result<(), String> {
    graphics::validate(id, p)?;
    match at {
        (Some(_), _) if is_container(n) || source::resolves(n) => {
            Err("A 3D effect on a group or layer goes on the group itself, not on its fill or stroke".into())
        }
        (Some(item), index) if crate::revolve::is_revolve(id) => crate::revolve::validate_item_of(doc, n, id, p, item, index),
        (None, _) if crate::revolve::is_revolve(id) => crate::revolve::validate_in(doc, n, id, p),
        (item, index) => validate_solid_for(doc, n, id, p, (item, Some(index))),
    }
}

/// Are 3D effect `id`'s parameter values `p` valid? The checks of [`validate_three_d`] that do not
/// build the art, for an edit that hides the effect: hidden, it draws nothing, so its object does
/// not need to fit.
pub fn validate_three_d_params(id: &str, p: &Value) -> Result<(), String> {
    graphics::validate(id, p)?;
    if crate::revolve::is_revolve(id) { crate::revolve::validate_params_of(id, p) } else { validate_solid_params(id, p) }
}

/// One surface: each facet a path shaded from `paint`, as a group with the paint's opacity and
/// blend mode (so overlapping facets don't add up their transparency). Under colored lights a solid
/// color with smooth facets is one composite of all its facets ([`composites_facets`]) unless
/// `faces`: then each facet is a face of its own, as in a gradient, so the faces can go in one order
/// with the faces of other solids. Under colored lights a gradient with transparent stops is drawn
/// opaque under one mask of its transparency, placed once on all the facets when it has no
/// placement of its own ([`crate::lighting::opaque_surface_paint`]).
fn surface(n: &Node, facets: Vec<Facet>, paint: &Paint, opacity: f32, blend: BlendMode, colored: bool, faces: bool) -> Node {
    surface_with_parts(n, facets, paint, (opacity, blend), colored, faces, (vec![], false))
}

/// [`surface`] with each face followed by the parts of the graphics that `parts` holds for its
/// facet (on Extrude & Bevel's side [`graphics::surface_art`], on Inflate's front and back
/// [`membrane_art`]): a face with parts becomes a group of the face and its parts, so nearer
/// faces drawn after it cover them too, and a material's highlight lies over both, unless `lifted`
/// leaves the highlights to the art over the faces ([`SurfaceArt::lifts`]). A surface
/// painted with a pattern takes no material highlight: a white coverage paint does not keep the
/// transparency of the pattern's tiles. `parts` is left out unless it holds one list for each facet.
fn surface_with_parts(
    n: &Node,
    facets: Vec<Facet>,
    paint: &Paint,
    (opacity, blend): (f32, BlendMode),
    colored: bool,
    faces: bool,
    (parts, lifted): (Vec<Vec<Arc<Node>>>, bool),
) -> Node {
    let mut parts = if parts.len() == facets.len() { parts } else { vec![] }.into_iter();
    if !faces && composites_facets(&facets, paint, colored) {
        let mut group = crate::lighting::solid_surface(n.id, &facets, paint);
        group.opacity = opacity;
        group.blend = blend;
        return group;
    }
    // Preserve existing white-light paints and alpha composition exactly.
    let (opaque, mask) = if colored { crate::lighting::opaque_surface_paint(paint, || facets_bounds(&facets)) } else { (paint.clone(), None) };
    let paint = &opaque;
    let children = facets
        .into_iter()
        .map(|face| {
            // Adjacent facets, antialiased on their own, would leave hairline seams: a narrow
            // stroke of the same paint closes them ([`seam_width`]).
            let seam = seam_width(&face);
            let path = face.path();
            let extra = parts.next().unwrap_or_default();
            let lit = |art: Node| {
                let art = if extra.is_empty() { art } else { Node::group(n.id, std::iter::once(Arc::new(art)).chain(extra).collect()) };
                if lifted || matches!(paint, Paint::Pattern { .. }) {
                    return Arc::new(art);
                }
                Arc::new(crate::lighting::highlighted(n.id, art, &path, seam, face.highlight))
            };
            if let Some(g) = face.rgb_gradient
                && (paint.color().is_some() || matches!(paint, Paint::Gradient(_)))
            {
                return lit(crate::lighting::facet_art(n.id, &path, paint, g, seam));
            }
            let items = crate::lighting::fills(paint, face.illumination, face.brightness, colored);
            let items = items
                .into_iter()
                .flat_map(|item| {
                    let AppearanceItem::Fill(fill) = &item else { return vec![item] };
                    let mut edge = crate::lighting::seam_stroke(fill.paint.clone(), seam);
                    edge.opacity = fill.opacity;
                    vec![item, AppearanceItem::Stroke(edge)]
                })
                .collect();
            lit(Node::path(n.id, path.clone(), Appearance { items, ..Default::default() }))
        })
        .collect();
    let mut group = Node::group(n.id, children);
    group.opacity = opacity;
    group.blend = blend;
    if let Some(mask) = mask {
        let bounds = group.visual_bounds().unwrap_or(Rect::ZERO).inflate(1.0, 1.0);
        let coverage = Node::path(n.id, craft_geom::shapes::rectangle(bounds), Appearance::basic(mask, Paint::None, 0.0));
        group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(coverage, true)));
    }
    group
}

/// The art of `graphics` on `facets`, the facets of one of Inflate's solids in
/// drawing order, built with their front and puffed back carrying the graphics
/// ([`vectorcraft_three_d::Inflate::map_surface`]): for each facet, the parts of the graphics on
/// its face to draw right after it, and the art over all of them when `layered`
/// ([`graphics::surface_art`]), shaded as a solid color is on
/// that facet. `copies` counts the bytes of the paint copies of the object's graphics. `None`
/// past the graphics' limits.
fn membrane_art(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    graphics: &[MappedGraphic],
    facets: &[Facet],
    copies: &mut usize,
    layered: bool,
) -> Option<SurfaceArt> {
    let shade = |f: &graphics::OnFace<'_>, c: vectorcraft_doc::color::Color| Paint::solid(crate::lighting::shade(c, f.facet.illumination));
    let mut out = SurfaceArt::on(facets.len());
    for face in [PlanarFace::Front, PlanarFace::Back].into_iter().filter(|face| graphics.iter().any(|g| g.face == *face)) {
        let on: Vec<graphics::OnFace<'_>> = facets.iter().map(|facet| graphics::OnFace { facet, face }).collect();
        let below = layered.then(|| out.layer_count());
        out.add(graphics::surface_art_over(symbols, id, (graphics, face), &on, &shade, copies, below)?);
    }
    Some(out.drawn())
}

/// The bounds of every facet of `facets` together (`Rect::ZERO` when none has any).
pub(crate) fn facets_bounds(facets: &[Facet]) -> Rect {
    facets.iter().filter_map(|f| f.path().bounds()).reduce(|a, c| a.union(c)).unwrap_or(Rect::ZERO)
}

/// The width of the stroke of a facet's own paint that closes the seams between `face` and its
/// neighbors. No wider than the facet is thick: seen at a grazing angle a facet can be thinner than
/// the stroke, and its stroke would then paint over its neighbors.
pub(crate) fn seam_width(face: &Facet) -> f64 {
    (face.thickness() / 2.0).clamp(0.05, MAX_SEAM)
}

/// The widest [`seam_width`], in points.
pub(crate) const MAX_SEAM: f64 = 0.75;

/// Is a surface of `facets` in `paint` one composite of all its facets when [`surface`] draws it
/// whole: a solid color under colored lights with smooth shading, and no material highlight?
fn composites_facets(facets: &[Facet], paint: &Paint, colored: bool) -> bool {
    colored && paint.color().is_some() && facets.iter().any(|face| face.rgb_gradient.is_some()) && facets.iter().all(|f| f.highlight.is_none())
}

/// `item`'s paint, its opacity times `member` (the opacity of the objects it is in) and its blend.
/// The faces of a solid do not overprint, so the blend is the one `item` knocks out with.
fn paint_of(item: &AppearanceItem, member: f32) -> (Paint, f32, BlendMode) {
    (item.paint().clone(), item.opacity() * member, item.knockout_blend())
}

/// `item`'s paint, borrowed (for checks that must not copy it).
fn paint_ref(item: &AppearanceItem) -> &Paint {
    match item {
        AppearanceItem::Fill(f) => &f.paint,
        AppearanceItem::Stroke(s) => &s.paint,
    }
}

/// Are `facets` drawn over an underlay of themselves ([`crate::lighting::sealed`],
/// [`crate::lighting::solid_surface`])? Under colored lights, when any facet takes a smooth light
/// ramp.
fn underlaid(facets: &[Facet], colored: bool) -> bool {
    colored && facets.iter().any(|f| f.rgb_gradient.is_some())
}

/// The most paint copies `surface` makes for one facet ([`facet_copies`]).
const MAX_FACET_COPIES: usize = 12;

/// Paint copies `surface` makes for `facets`: two per facet (fill and seam stroke), twice that when
/// the facets lie over an underlay of themselves, and [`MAX_FACET_COPIES`] when colored lights also
/// give each facet derived paints in three channels (`lighting::solid_surface`).
fn facet_copies(facets: &[Facet], paint: &Paint, colored: bool) -> usize {
    let per_facet = match (underlaid(facets, colored), paint.color().is_some()) {
        (true, true) => MAX_FACET_COPIES,
        (true, false) => 4,
        (false, _) => 2,
    };
    facets.len().saturating_mul(per_facet)
}

/// The steps of 3D geometry ([`spend_geometry_work`]) comparing two faces that overlap on the
/// drawing counts as.
const OVERLAP_WORK: usize = 16;

/// The area `item` paints on `path`, and the rule that fills it: the path itself for a fill, the
/// stroke's outline (whose contours nest as its holes do) for a stroke. A stroke whose outline takes
/// more steps than are left ([`crate::geometry::spend_stroke_work`]) gives no area.
fn region(path: &PathData, rule: FillRule, item: &AppearanceItem) -> (PathData, FillRule) {
    match item {
        AppearanceItem::Stroke(s) if s.width > 0.0 && s.width.is_finite() => {
            let fits = crate::geometry::spend_stroke_work(path, s);
            (if fits { crate::stroke::outline_region(path, rule, s) } else { PathData::default() }, FillRule::EvenOdd)
        }
        _ => (path.clone(), rule),
    }
}

/// An opaque path covering the region the item's paint occupies on the flat art.
fn paint_area(shape: &Profile, item: &AppearanceItem) -> Arc<Node> {
    let (path, fill_rule) = region(&shape.path, shape.rule, item);
    let white = Paint::solid(vectorcraft_doc::color::Color::rgb(1.0, 1.0, 1.0));
    let mut area = Node::path(NodeId(0), path, Appearance::basic(white, Paint::None, 0.0));
    if let NodeKind::Path { rule, .. } = &mut area.kind {
        *rule = fill_rule;
    }
    Arc::new(area)
}

/// One part of [`solid_parts`]: a fill or stroke, its shape's opacity, the region it paints and its
/// fill rule, its shape's scopes, the index of its shape, and the width below which a bevel leaves
/// its holes as they are ([`stroke_gaps::width_limit`]).
type Part<'a> = (&'a AppearanceItem, f32, PathData, FillRule, &'a [Scope], usize, f64);

fn solid_items(shape: &Profile) -> impl Iterator<Item = &AppearanceItem> {
    let top_fill = shape.items.iter().rposition(|i| matches!(i, AppearanceItem::Fill(_)));
    shape.items.iter().enumerate().filter(move |(k, i)| Some(*k) == top_fill || matches!(i, AppearanceItem::Stroke(_))).map(|(_, i)| i)
}

/// The fills and strokes 3D effect `id` draws for `shapes`: every one for Rotate, which draws a
/// plane for each ([`meshes_for`]), and [`solid_items`] for the other effects.
fn drawn_items<'a>(id: &str, shapes: &'a [Profile]) -> Box<dyn Iterator<Item = &'a AppearanceItem> + 'a> {
    if is_plane(id) { Box::new(shapes.iter().flat_map(|s| s.items.iter())) } else { Box::new(shapes.iter().flat_map(solid_items)) }
}

/// The parts Extrude & Bevel and Inflate build solids from: each shape's top fill and its strokes,
/// a group's members from the back up, each with its shape's opacity, the region it paints and its
/// shape's scopes. The solids share the bounds of all their parts (`fallback` when none has any):
/// one center to turn, twist and taper about, and Inflate's grid reaches over the strokes' outlines.
fn solid_parts(shapes: &[Profile], fallback: Rect) -> (Vec<Part<'_>>, Rect) {
    let parts: Vec<Part> = shapes
        .iter()
        .enumerate()
        .flat_map(|(member, s)| {
            solid_items(s).map(move |i| {
                let (area, rule) = region(&s.path, s.rule, i);
                (i, s.opacity, area, rule, s.scopes.as_slice(), member, 0.0)
            })
        })
        .collect();
    let bounds = parts.iter().filter_map(|(_, _, area, ..)| area.bounds()).reduce(|a, c| a.union(c)).unwrap_or(fallback);
    (parts, bounds)
}

/// [`solid_parts`] for effect `id` with parameters `p`, which leaves the gaps of the strokes
/// unbeveled ([`stroke_gaps::width_limit`]) when it has a bevel.
fn beveled_parts<'a>(id: &str, p: &Value, shapes: &'a [Profile], fallback: Rect) -> (Vec<Part<'a>>, Rect) {
    let (mut parts, bounds) = solid_parts(shapes, fallback);
    set_gap_limits(id, p, shapes, &mut parts);
    (parts, bounds)
}

/// Sets the bevel gap limit for parts that keep their painted area.
fn set_gap_limits<'a, 'p>(id: &str, p: &Value, shapes: &[Profile], parts: impl IntoIterator<Item = &'p mut Part<'a>>)
where
    'a: 'p,
{
    let options = match id {
        EXTRUDE => extrude_options(p),
        CLASSIC_EXTRUDE => classic_extrude_options(p),
        _ => return,
    };
    if options.depth > 0.0 && options.bevel.is_some_and(|b| b.width > 0.0) {
        for (item, _, area, _, _, member, upright_holes) in parts {
            *upright_holes = shapes.get(*member).map_or(0.0, |s| stroke_gaps::width_limit(&s.path, s.rule, item, area));
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many solids [`built_solids`] and [`meshes_for`] have built on this thread, for the tests.
    /// Rotate's planes drawn, the solids built to cast a shadow ([`cast_shadow`]) and Revolve's
    /// surfaces count too.
    pub(crate) static SOLIDS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many Extrude & Bevel (Classic included) and Inflate solids [`facets`] and
    /// [`built_solids`] have built on this thread, for the tests. The solids built to cast a shadow
    /// ([`cast_shadow`]) count too.
    static SOLID_GEOMETRY_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The limit [`object_face_limit`] gives on this thread: [`MAX_OBJECT_FACES`] unless a test sets
    /// a lower one, so that a test of the limit builds small solids.
    pub(crate) static OBJECT_FACE_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_OBJECT_FACES) };
}

/// Most faces the Extrude & Bevel or Inflate solids of one effect on one object keep together:
/// [`MAX_OBJECT_FACES`].
#[cfg(not(test))]
fn object_face_limit() -> usize {
    MAX_OBJECT_FACES
}

/// Most faces the Extrude & Bevel or Inflate solids of one effect on one object keep together:
/// [`MAX_OBJECT_FACES`], or the lower limit a test set in [`OBJECT_FACE_LIMIT`].
#[cfg(test)]
fn object_face_limit() -> usize {
    OBJECT_FACE_LIMIT.with(std::cell::Cell::get)
}

/// The solids Extrude & Bevel (Classic included) or Inflate `id` with parameters `p` builds from
/// `parts` ([`solid_parts`]) about `bounds`, one result for each part in order, each built only as
/// the iterator reaches it. A stroke's solid past its own limits is `None` (left out of the art, its
/// faces not counted); a fill's is an error. The faces of the solids kept count together: once they
/// pass `limit` ([`object_face_limit`] for the art) the result is an error, and
/// no later part is built. An error ends the iterator.
fn built_solids<'a>(
    id: &'a str,
    p: &'a Value,
    parts: &'a [Part<'a>],
    bounds: Rect,
    limit: usize,
) -> impl Iterator<Item = Result<Option<Vec<Facet>>, String>> + 'a {
    built_solids_cast(id, p, parts, bounds, limit, false, false, None).map(|r| r.map(|s| s.map(|(f, _)| f)))
}

/// One solid's facets and, when its shadow is cast, the faces it is cast from.
type CastingSolid = (Vec<Facet>, Option<SolidFaces>);

/// The surfaces of an object's solids, and the faces each solid kept for its shadow
/// ([`surfaces_for`]).
type SurfacesAndFaces = (Vec<Arc<Node>>, Vec<Option<SolidFaces>>);

/// [`built_solids`], and with `cast` for Extrude & Bevel or Inflate each solid's faces its shadow
/// is cast from, from the same build ([`SolidFaces`]). With `membrane`, Inflate's solids are built
/// with the pieces of their front and puffed back carrying where they lie in the art's plane, for
/// the graphics drawn on them ([`vectorcraft_three_d::Inflate::map_surface`]). The solid of part
/// `side`, when there is one, is built with the pieces of its side carrying where they lie on it
/// unrolled, for the graphics on Extrude & Bevel's side ([`side_carrier`]).
#[allow(clippy::too_many_arguments)] // the build's inputs and the two surfaces that carry graphics
fn built_solids_cast<'a>(
    id: &'a str,
    p: &'a Value,
    parts: &'a [Part<'a>],
    bounds: Rect,
    limit: usize,
    cast: bool,
    membrane: bool,
    side: Option<usize>,
) -> impl Iterator<Item = Result<Option<CastingSolid>, String>> + 'a {
    // Inflate's eye is placed for every puff together, as far away as the highest needs.
    let mut inflated = (id == INFLATE).then(|| -> Box<dyn Iterator<Item = Result<CastingSolid, String>>> {
        let shapes: Vec<(&PathData, FillRule)> = parts.iter().map(|(_, _, area, rule, ..)| (area, *rule)).collect();
        let (o, view) = (Inflate { map_surface: membrane, ..inflate_options(p) }, view_options(p));
        if cast {
            Box::new(vectorcraft_three_d::inflate_shadowed(&shapes, bounds, o, view).map(|r| r.map(|(f, faces)| (f, Some(faces)))))
        } else {
            Box::new(vectorcraft_three_d::inflate_each(&shapes, bounds, o, view).map(|r| r.map(|f| (f, None))))
        }
    });
    let mut kept = 0usize;
    let mut ended = false;
    parts.iter().enumerate().map_while(move |(k, (item, _, area, rule, _, _, upright_holes))| {
        if ended {
            return None;
        }
        #[cfg(test)]
        SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
        let built = match inflated.as_mut() {
            Some(each) => {
                #[cfg(test)]
                SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + 1));
                each.next().unwrap_or_else(|| Ok((vec![], None)))
            }
            None if side == Some(k) => side_facets_and_faces(area, *rule, bounds, p, cast, *upright_holes),
            None => facets_and_faces(id, area, *rule, bounds, p, cast, *upright_holes),
        };
        let result = match built {
            Ok(f) => {
                kept = kept.saturating_add(f.0.len());
                if kept > limit { Err(vectorcraft_three_d::TOO_COMPLEX_SOLID.to_string()) } else { Ok(Some(f)) }
            }
            Err(_) if matches!(item, AppearanceItem::Stroke(_)) => Ok(None),
            Err(e) => Err(e),
        };
        ended = result.is_err();
        Some(result)
    })
}

/// What a face of one of the solids [`art_for`] draws in one order was built from: the facet's
/// depth, whether it is a side face and whether it is turned away from the viewer, the bounds of
/// its polygon, the index of its shape, and whether its solid is that shape's fill or one of its
/// strokes that covers the fill's whole edge. A face that [`convex_face`] takes also keeps its
/// polygon and plane, for [`local_order`]; every other face has an empty `outline` and no `plane`.
struct Placed {
    depth: f64,
    side: bool,
    away: bool,
    bounds: Rect,
    member: usize,
    paints: Paints,
    outline: Vec<Point>,
    plane: Option<DepthPlane>,
}

/// The part of its shape a face's solid is built from ([`Placed`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Paints {
    Fill,
    /// A stroke whose solid holds the fill's whole edge and hides it: one with a width, without
    /// dashes, a width profile or a brush, painted with a solid color or a gradient without
    /// transparent stops, on a shape whose subpaths are all closed, extruded (an inflated fill can
    /// rise in front of its stroke).
    Stroke,
    Other,
}

/// Can a stroke's solid on a shape with outline `path` hold the fill's edge ([`Paints::Stroke`])
/// under the effect `effect`? Only when the subpaths are all closed and the effect extrudes: an
/// inflated fill can rise in front of its stroke.
fn holds_edge(effect: &str, path: &PathData) -> bool {
    effect != INFLATE && path.subpaths.iter().all(|p| p.closed)
}

impl Paints {
    /// What `item` of a shape is, its stroke's solid able to hold the fill's edge when `closed`
    /// ([`holds_edge`]).
    fn of(item: &AppearanceItem, closed: bool) -> Self {
        match item {
            AppearanceItem::Fill(_) => Paints::Fill,
            AppearanceItem::Stroke(s)
                if closed
                    && s.width > 0.0
                    && s.width.is_finite()
                    && s.dash.is_none()
                    && s.profile.is_none()
                    && s.brush.is_none()
                    && match &s.paint {
                        Paint::Solid { .. } => true,
                        Paint::Gradient(_) => crate::lighting::opaque_paint(&s.paint).1.is_none(),
                        _ => false,
                    } =>
            {
                Paints::Stroke
            }
            AppearanceItem::Stroke(_) => Paints::Other,
        }
    }
}

impl Placed {
    /// The face of `f`, of shape `member`'s part `paints`.
    fn of(f: &Facet, member: usize, paints: Paints) -> Self {
        let mut points = f.contours.iter().flatten();
        let bounds = points.next().map_or(Rect::ZERO, |p| points.fold(Rect::from_points(*p, *p), |r, q| r.union_pt(*q)));
        let local = convex_face(f).is_some();
        let outline = f.contours.first().filter(|_| local).cloned().unwrap_or_default();
        let plane = f.plane.filter(|_| local);
        Placed { depth: f.depth, side: f.side, away: f.away, bounds, member, paints, outline, plane }
    }
}

/// The most pairs of faces [`local_order`] compares, together with the steps it takes to break
/// rings of them ([`drawn_in_pairs_order`]), and the most pairs [`cut_stroke_faces`] compares. A
/// pair not compared by then adds no constraint on the order (the pairs that were compared can
/// still move its faces), and once the steps run out the first face left by depth goes next only
/// when no face can.
const MAX_LOCAL_CHECKS: usize = 4_000_000;

/// The polygon of `f` and the sign of its turns, when `f` is a face turned toward the viewer other
/// than a planar end, with a plane and one convex contour: a face [`local_order`] and
/// [`cut_stroke_faces`] work on.
fn convex_face(f: &Facet) -> Option<(&[Point], f64)> {
    if f.away || f.end.is_some() || f.plane.is_none() || f.contours.len() != 1 {
        return None;
    }
    let c = f.contours.first()?;
    Some((c, convex(c)?))
}

/// The bounds of polygon `p` (`Rect::ZERO` when it has no points).
fn polygon_bounds(p: &[Point]) -> Rect {
    let mut points = p.iter();
    points.next().map_or(Rect::ZERO, |q| points.fold(Rect::from_points(*q, *q), |r, q| r.union_pt(*q)))
}

/// Do rectangles `a` and `b` overlap (more than along an edge)?
fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// The most cuts of one face that the art on it goes around.
const MAX_FACE_CUTS: usize = 16;

/// How near a piece of a face a cut is for the piece to keep it, in points: farther than art goes past
/// the edges of a face.
const CUT_REACH: f64 = 2.0;

/// Does the line from `a` to `b` pass through `area`?
fn passes(a: Point, b: Point, area: Rect) -> bool {
    let d = b - a;
    let sides = rect_corners(area).map(|c| d.cross(c - a));
    Rect::from_points(a, b).overlaps(area) && !sides.iter().all(|s| *s > 0.0) && !sides.iter().all(|s| *s < 0.0)
}

/// How many faces [`cut_stroke_faces`] may add to solids painted by `items` that hold `faces` faces
/// and whose paint copies take `paint_bytes` so far: as many as keep the faces within
/// [`object_face_limit`] and the copies within the allowance, each added face counted as
/// [`MAX_FACET_COPIES`] copies of the costliest stroke's paint.
fn cut_room<'a>(items: impl Iterator<Item = &'a AppearanceItem>, faces: usize, paint_bytes: usize) -> usize {
    let per_face = items
        .filter(|item| matches!(item, AppearanceItem::Stroke(_)))
        .map(|item| {
            let mut copies = 0usize;
            crate::revolve::paint_copies_add(&mut copies, MAX_FACET_COPIES, paint_ref(item));
            copies
        })
        .max()
        .unwrap_or(0)
        .max(1);
    let affordable = crate::revolve::MAX_PAINT_COPIES.saturating_sub(paint_bytes) / per_face;
    object_face_limit().saturating_sub(faces).min(affordable)
}

/// In `solids`, each solid's part ([`Paints`]), its shape's index and its faces, cut each face of a
/// stroke that does not cover the fill's edge ([`Paints::Other`]) that passes through the plane of a
/// face of the same shape's fill, or of a face of another of the shape's strokes, where the two
/// overlap on the drawing ([`cut_through`]). Of two such strokes, the later one's faces are cut
/// against the earlier one's; a covering stroke's faces ([`Paints::Stroke`]) are never cut, and an
/// other stroke's faces are cut against them. At most `room` pieces are added, the object's solids
/// together.
fn cut_stroke_faces(solids: &mut [(Paints, usize, &mut Vec<Facet>)], mut room: usize) {
    let mut checks = 0usize;
    for k in 0..solids.len() {
        let Some((Paints::Other, shape)) = solids.get(k).map(|(p, s, _)| (*p, *s)) else { continue };
        let walls: Vec<usize> = (0..solids.len())
            .filter(|&j| {
                solids.get(j).is_some_and(|(p, s, _)| {
                    *s == shape
                        && match p {
                            Paints::Fill | Paints::Stroke => true,
                            Paints::Other => j < k,
                        }
                })
            })
            .collect();
        for j in walls {
            let (wall, stroke) = if j < k {
                let (before, from) = solids.split_at_mut(k);
                (&**before[j].2, &mut *from[0].2)
            } else {
                let (before, from) = solids.split_at_mut(j);
                (&**from[0].2, &mut *before[k].2)
            };
            cut_through(wall, stroke, &mut room, &mut checks);
        }
    }
}

/// Cut each face of `stroke` that passes through the plane of a face of `solid` (the fill's or
/// another stroke's) where their polygons overlap on the drawing, along the line where their depths
/// meet, so that each piece is wholly in front of or behind that face there ([`local_order`] can
/// then order them). A dash's end, which crosses the edge of the fill it is drawn on, is cut into its
/// part outside the fill, in front of the fill's wall, and its part inside, behind it. A piece keeps
/// the part of the face's curved outline on its side of the cut. The first piece of a face takes its
/// place, the others go at the end. Each cut adds a face out of `room`, and each pair compared counts
/// in `checks` ([`MAX_LOCAL_CHECKS`]); cutting stops when either runs out.
fn cut_through(solid: &[Facet], stroke: &mut Vec<Facet>, room: &mut usize, checks: &mut usize) {
    // The faces from left to right: a face is compared with those that start left of its end.
    let mut walls: Vec<(&Facet, &[Point], f64, Rect)> =
        solid.iter().filter_map(|f| convex_face(f).map(|(c, turn)| (f, c, turn, polygon_bounds(c)))).collect();
    if walls.is_empty() {
        return;
    }
    walls.sort_by(|a, b| a.3.x0.total_cmp(&b.3.x0));
    let mut k = 0;
    while k < stroke.len() {
        let mut extent = stroke.get(k).and_then(convex_face).map(|(c, _)| polygon_bounds(c));
        for &(wall, outline, turn, bounds) in &walls {
            let Some(at) = extent.filter(|e| bounds.x0 < e.x1) else { break };
            if *checks >= MAX_LOCAL_CHECKS || *room == 0 || !spend_geometry_work(1) {
                return;
            }
            *checks += 1;
            if !rects_overlap(at, bounds) {
                continue;
            }
            let Some(s) = stroke.get(k) else { break };
            let Some((c, _)) = convex_face(s) else { break };
            if let Some((near, far)) = cut(s, c, wall, outline, turn) {
                *room -= 1;
                // Two pieces, each cut out of the face's outline.
                spend_face_work(2);
                extent = convex_face(&near).map(|(c, _)| polygon_bounds(c));
                stroke[k] = near;
                stroke.push(far);
            }
        }
        k += 1;
    }
}

/// Face `s` (polygon `c`) cut where its depth meets that of face `wall` (convex polygon `outline`,
/// turning with sign `turn`): its piece nearer the viewer than the wall's plane and its piece
/// farther. `None` when the two do not overlap on the drawing or `s` is on one side of the wall's
/// plane wherever they do, and when comparing them takes more steps than are left for 3D geometry
/// ([`spend_geometry_work`]).
fn cut(s: &Facet, c: &[Point], wall: &Facet, outline: &[Point], turn: f64) -> Option<(Facet, Facet)> {
    if !spend_geometry_work(OVERLAP_WORK) {
        return None;
    }
    let ahead = |p: Point| Some(s.depth_at(p)? - wall.depth_at(p)?);
    let overlap = clip_convex(c, outline, turn);
    centroid(&overlap)?;
    let tolerance = 1e-6;
    let (mut nearer, mut farther) = (false, false);
    for p in &overlap {
        let d = ahead(*p)?;
        nearer |= d > tolerance;
        farther |= d < -tolerance;
    }
    if !(nearer && farther) {
        return None;
    }
    let (a, b) = (s.plane?, wall.plane?);
    let values: Vec<f64> = match (a.eye, b.eye) {
        (Some(e), Some(f)) if e == f && a.center == b.center => {
            // With perspective the depths themselves are not linear on the drawing, but where they
            // meet is a line: (dA - aA e)(nzB - aB) = (dB - aB e)(nzA - aA), with aX = (nX · p) / e,
            // whose difference is linear. Its sign is that of the depths' difference over the
            // product of the two denominators, taken at the middle of the face.
            let at = |p: Point| {
                let (x, y) = (p.x - a.center.x, p.y - a.center.y);
                let (aa, ab) = ((a.normal[0] * x + a.normal[1] * y) / e, (b.normal[0] * x + b.normal[1] * y) / e);
                let (da, db) = (a.normal[2] - aa, b.normal[2] - ab);
                ((a.offset - aa * e) * db - (b.offset - ab * e) * da, da * db)
            };
            let sign = at(centroid(c)?).1.signum();
            c.iter().map(|p| at(*p).0 * sign).collect()
        }
        _ => c.iter().map(|p| ahead(*p)).collect::<Option<_>>()?,
    };
    let latest = facet_cut(c, s.outline.as_ref(), &values, (outline, turn), wall.outline.as_ref());
    let piece = |sign: f64| {
        let points = half(c, &values, sign);
        let mid = centroid(&points)?;
        let mut f = s.clone();
        f.depth = s.depth_at(mid).unwrap_or(s.depth);
        f.outline = s.outline.as_ref().and_then(|o| clip_to_side(o, c, &values, sign));
        // One more than the art goes around shows that the list may not hold them all. The pieces of such
        // a piece keep its list: a cut that it lacks may be near them.
        if s.cuts.len() <= MAX_FACE_CUTS {
            let bounds = f.outline.as_ref().and_then(PathData::bounds).unwrap_or_else(|| polygon_bounds(&points));
            let near = bounds.inflate(CUT_REACH, CUT_REACH);
            f.cuts = s.cuts.iter().copied().chain(latest).filter(|cut| passes(cut.line[0], cut.line[1], near)).take(MAX_FACE_CUTS + 1).collect();
        }
        f.contours = vec![points];
        // A piece keeps where the whole face lies on the side: the parts of the side's graphics
        // drawn on it are cut to its own outline ([`graphics::SurfaceFace::curved`]).
        Some(f)
    };
    Some((piece(1.0)?, piece(-1.0)?))
}

/// The points where the line on which `values` (one per point of polygon `c`, varying linearly along
/// each edge) is 0 crosses the edges of `c`, each with the edge it lies on.
fn crossings(c: &[Point], values: &[f64]) -> Vec<(Point, [Point; 2])> {
    let mut out = vec![];
    for (j, (&a, &va)) in c.iter().zip(values).enumerate() {
        let k = (j + 1) % c.len();
        let (Some(&b), Some(&vb)) = (c.get(k), values.get(k)) else { continue };
        if (va >= 0.0) != (vb >= 0.0) {
            out.push((a.lerp(b, va / (va - vb)), [a, b]));
        }
    }
    out
}

/// The cut along the line across polygon `c` on which `values` ([`crossings`]) is 0, where the face
/// passes through the one with the convex polygon `wall`, which turns with sign `turn`, or with the
/// curved outline `wall_outline`. `None` when the line does not meet the wall. For a face with the
/// curved outline `curved`, which may go on past its polygon, the line goes on to the ends of its bounds.
fn facet_cut(
    c: &[Point],
    curved: Option<&PathData>,
    values: &[f64],
    (wall, turn): (&[Point], f64),
    wall_outline: Option<&PathData>,
) -> Option<FacetCut> {
    let crossings = crossings(c, values);
    let &[(from, first), (to, last)] = crossings.as_slice() else { return None };
    let length = from.distance(to);
    if length.is_nan() || length <= 1e-9 {
        return None;
    }
    let (mut line, mut ends) = ([from, to], [first, last]);
    if let Some(bounds) = curved.and_then(PathData::bounds) {
        let along = (to - from) / length;
        let reach = rect_corners(bounds).map(|p| along.dot(p - from));
        line = [reach.into_iter().fold(0.0, f64::min), reach.into_iter().fold(length, f64::max)].map(|t| from + along * t);
        ends = line.map(|p| [p, p + Vec2::new(-along.y, along.x)]);
    }
    if let Some(outline) = wall_outline {
        return curved_wall_cut(line, ends, outline);
    }
    // How far along the line the wall starts and ends.
    let ([from, to], [mut start, mut end]) = (line, [0.0, 1.0]);
    for (&a, &b) in wall.iter().zip(wall.iter().cycle().skip(1)) {
        let inside = |p: Point| (b - a).cross(p - a) * turn;
        let (at_from, at_to) = (inside(from), inside(to));
        if at_from < 0.0 && at_to < 0.0 {
            return None;
        }
        if (at_from < 0.0) == (at_to < 0.0) {
            continue;
        }
        let t = at_from / (at_from - at_to);
        if at_from < 0.0 && t > start {
            (start, ends[0]) = (t, [a, b]);
        } else if at_to < 0.0 && t < end {
            (end, ends[1]) = (t, [a, b]);
        }
    }
    (start < end).then(|| FacetCut { line, wall: [start, end].map(|t| from.lerp(to, t)), ends })
}

/// The cut along `line`, whose ends have the lines `ends` across them, at a wall with the curved outline
/// `outline`. The wall covers the line from the first point where it crosses the outline to the last, and
/// from or to an end that lies inside. On a line that misses the outline, the part that it covers is a
/// point at the middle. `None` when the outline takes more steps than are left for 3D geometry
/// ([`spend_geometry_work`]).
fn curved_wall_cut(line: [Point; 2], ends: [[Point; 2]; 2], outline: &PathData) -> Option<FacetCut> {
    if !spend_geometry_work(outline.subpaths.iter().map(|sp| sp.segment_count()).sum()) {
        return None;
    }
    let path = outline.to_bezpath();
    let [from, to] = line;
    let across = Line::new(from, to);
    // The crossings by how far along the line they are, each with the outline's tangent there.
    let mut hits: Vec<(f64, [Point; 2])> = vec![];
    for seg in path.segments() {
        let first = seg.to_cubic().deriv();
        let (second, third) = (first.deriv(), first.deriv().deriv());
        hits.extend(seg.intersect_line(across).into_iter().filter_map(|hit| {
            let (t, p) = (hit.segment_t.clamp(0.0, 1.0), across.eval(hit.line_t));
            let tangents = [first.eval(t), second.eval(t), third.eval(t)].map(Point::to_vec2);
            let tangent = tangents.into_iter().find(|v| v.hypot() > 1e-9)?;
            Some((hit.line_t, [p, p + tangent / tangent.hypot()]))
        }));
    }
    let first = hits.iter().min_by(|a, b| a.0.total_cmp(&b.0)).copied();
    let last = hits.iter().max_by(|a, b| a.0.total_cmp(&b.0)).copied();
    let goes_on = |end: Point, hit: Option<(f64, [Point; 2])>, t: f64| hit.is_none_or(|(at, _)| (at - t).abs() > 1e-9) && path.winding(end) != 0;
    let first = if goes_on(from, first, 0.0) { Some((0.0, ends[0])) } else { first };
    let last = if goes_on(to, last, 1.0) { Some((1.0, ends[1])) } else { last };
    let middle = from.midpoint(to);
    let nowhere = (0.5, [middle, middle + Vec2::new(from.y - to.y, to.x - from.x)]);
    let (first, last) = first.zip(last).filter(|(first, last)| first.0 < last.0).unwrap_or((nowhere, nowhere));
    Some(FacetCut { line, wall: [first, last].map(|(t, _)| across.eval(t)), ends: [first.1, last.1] })
}

/// Curved outline `outline` of a face with polygon `c`, cut along the line where `values` (one per
/// point of `c`, varying linearly along each edge) is 0, keeping the side where `sign` times them is
/// at least 0. `None` when the line does not cross `c` at two points, nothing is left, the outline is
/// too complex to cut, or the cut takes more steps than are left for 3D geometry
/// ([`spend_boolean_work`]).
fn clip_to_side(outline: &PathData, c: &[Point], values: &[f64], sign: f64) -> Option<PathData> {
    let crossings = crossings(c, values);
    let &[(q0, _), (q1, _)] = crossings.as_slice() else { return None };
    let along = q1 - q0;
    let length = along.hypot();
    if length.is_nan() || length <= 1e-9 {
        return None;
    }
    let along = along / length;
    let (inside, _) = c.iter().zip(values).find(|(_, v)| **v * sign > 0.0)?;
    let mut across = Vec2::new(-along.y, along.x);
    if (*inside - q0).dot(across) < 0.0 {
        across = -across;
    }
    let bounds = outline.bounds()?.union(polygon_bounds(c));
    let reach = 2.0 * (bounds.width() + bounds.height() + (q0 - bounds.center()).hypot()) + 1.0;
    let mut side = BezPath::new();
    side.move_to(q0 - along * reach);
    side.line_to(q0 + along * reach);
    side.line_to(q0 + along * reach + across * reach);
    side.line_to(q0 - along * reach + across * reach);
    side.close_path();
    let side = PathData::from_bezpath(&side);
    if !spend_boolean_work([outline, &side]) {
        return None;
    }
    let precision = craft_pathops::DEFAULT_PRECISION;
    let kept = craft_pathops::try_boolean(outline, FillRule::NonZero, &side, FillRule::NonZero, BoolOp::Intersect, precision).ok()?;
    kept.bounds().is_some().then_some(kept)
}

/// The part of polygon `p` where `sign` times `values` (one per point, varying linearly along each
/// edge) is at least 0.
fn half(p: &[Point], values: &[f64], sign: f64) -> Vec<Point> {
    let mut out = vec![];
    for (j, (&a, &va)) in p.iter().zip(values).enumerate() {
        let k = (j + 1) % p.len();
        let (Some(&b), Some(&vb)) = (p.get(k), values.get(k)) else { continue };
        let (sa, sb) = (va * sign, vb * sign);
        if sa >= 0.0 {
            out.push(a);
        }
        if (sa >= 0.0) != (sb >= 0.0) {
            out.push(a.lerp(b, sa / (sa - sb)));
        }
    }
    out
}

/// `order` (back to front), when it draws a face of one of a shape's strokes and an overlapping face
/// of the same shape's fill or strokes the wrong way round for their depths where they overlap on
/// the drawing, with every pair of overlapping faces that keep a polygon and a plane
/// ([`convex_face`]: turned toward the viewer, not a planar end), of any shape, put in the order of
/// their depths where they overlap: the face nearer the viewer there goes after the other. A fill
/// wall and a face of the same shape's covering stroke ([`Paints::Stroke`]) keep their order. Each
/// face otherwise keeps its place in `order`, so a fill wall in the gap between two dashes stays
/// where its depth puts it. A cycle of such pairs is broken at one of its own faces
/// ([`drawn_in_pairs_order`]).
/// A face drawn last (a planar end turned toward the viewer, at depth `f64::MAX`) keeps its place:
/// no face moves across it. Otherwise `order` as it is.
fn local_order(faces: &[Placed], order: Vec<usize>) -> Vec<usize> {
    if u32::try_from(faces.len()).is_err() {
        return order;
    }
    // Planar faces from every member, from left to right for a sweep along x.
    let mut sweep: Vec<usize> = (0..faces.len()).filter(|&k| faces[k].outline.len() >= 3 && faces[k].plane.is_some()).collect();
    sweep.sort_by(|&a, &b| faces[a].bounds.x0.total_cmp(&faces[b].bounds.x0));
    // A fill wall and a face of the same shape's covering stroke keep the order [`draw_order`] gave
    // them: the stroke's solid holds the wall, which never shows.
    let covered = |f: &Placed, s: &Placed| f.paints == Paints::Fill && f.side && s.paints == Paints::Stroke && f.member == s.member;
    // Is any pair drawn in the wrong order where its faces overlap?
    let mut position = vec![0usize; faces.len()];
    for (at, &k) in order.iter().enumerate() {
        position[k] = at;
    }
    let mut checks = 0usize;
    let mut misordered = false;
    'probe: for (i, &f) in sweep.iter().enumerate() {
        let a = &faces[f];
        for &s in sweep.iter().skip(i + 1).take_while(|&&s| faces[s].bounds.x0 < a.bounds.x1) {
            if checks >= MAX_LOCAL_CHECKS || !spend_geometry_work(1) {
                break 'probe;
            }
            checks += 1;
            let b = &faces[s];
            if covered(a, b) || covered(b, a) || !rects_overlap(a.bounds, b.bounds) {
                continue;
            }
            if nearer_where_overlapping(a, b).is_some_and(|a_nearer| a_nearer != (position[f] > position[s])) {
                misordered = true;
                break 'probe;
            }
        }
    }
    if !misordered {
        return order;
    }
    // Moving those faces must not carry them past any other face they overlap, so every pair of
    // faces with a polygon and a plane that overlap goes in the order of their depths there.
    // Each pair in its order: a face, and a face drawn after it (as `u32`: there are fewer faces
    // than that, which is checked above).
    let mut pairs: Vec<(u32, u32)> = vec![];
    'pairs: for (i, &k) in sweep.iter().enumerate() {
        let a = &faces[k];
        for &j in sweep.iter().skip(i + 1).take_while(|&&j| faces[j].bounds.x0 < a.bounds.x1) {
            if checks >= MAX_LOCAL_CHECKS || !spend_geometry_work(1) {
                break 'pairs;
            }
            checks += 1;
            let b = &faces[j];
            if !rects_overlap(a.bounds, b.bounds) {
                continue;
            }
            let a_later = if covered(a, b) || covered(b, a) {
                position[k] > position[j]
            } else {
                let Some(a_nearer) = nearer_where_overlapping(a, b) else { continue };
                a_nearer
            };
            pairs.push(if a_later { (j as u32, k as u32) } else { (k as u32, j as u32) });
        }
    }
    // Breaking rings has what is left of the limit.
    let last: Vec<bool> = faces.iter().map(|f| f.depth >= f64::MAX).collect();
    let most = MAX_LOCAL_CHECKS.saturating_sub(checks);
    let mut room = most;
    let order = drawn_in_pairs_order(order, &position, &last, pairs, &mut room);
    spend_geometry_work(most.saturating_sub(room));
    order
}

/// `order` with each face after the faces that go before it: each of `pairs` is a face and a face
/// drawn after it, `position` is each face's place in `order`, and `last` says of each face
/// whether it is drawn last. Each step draws the face that comes first in `order` of those whose
/// faces before are drawn. A face drawn last goes only after every face before it in `order`, so
/// a face before it never waits for it or for a face after it: those pairs, with the face drawn
/// last itself or with a face that follows it, are drawn the wrong way round.
///
/// When no face can go next, some of the faces left go before each other in a ring, or wait for a
/// face drawn last or one that follows it. The faces that go before the first face left in `order`
/// are followed back, among the faces that come before the next face drawn last, to the first
/// group found that waits for no other of them ([`RingFinder::behind`]): a ring, or one face. That
/// group gives up its face that comes first in `order`. So when the first face left is in the
/// group, it goes next, as it would with no ring looked for; when it only waits for the group, a
/// face of the group goes instead, and the only other pairs drawn the wrong way round are pairs of
/// a ring.
///
/// Every face and pair looked at takes one from `room`. The search is kept from one stop to the
/// next and goes on from where it stopped, and a face that is drawn is dropped from a list the
/// next time the list is looked at, so rings of a few faces take a few steps a face whether they
/// stand apart, all lie behind one face or lie one behind the other. Two costs are not in
/// proportion to the faces. A ring that is still a ring after it gives up a face is walked again
/// from the face the search reached it by, so a large ring can cost about its pairs for each face
/// it gives up: the square of its faces, even when each waits for few others (3,200 faces with
/// four pairs each at random take about 3,000,000 steps). And a face at or
/// after the next face drawn last is passed over again each time a face that waits for it is
/// looked at. Once `room` runs out the first face left in `order` goes next, ring or not.
/// A first face left that waits only for the next face drawn last or faces after it goes next
/// with no search, at no cost.
///
/// An `order` and `position` that do not agree, or a pair of a face that is not in them, give
/// `order` back.
///
/// The pairs come at 8 bytes each and are dropped once the lists of the faces after each face
/// are made, 4 bytes a pair; the lists of the faces before each face, as many again, are made
/// when a ring is first looked for, a step a pair not taken from `room`, and only when the room
/// left is at least a quarter of the pairs: with less, no ring is looked for and the first face
/// left goes next. So a solid whose comparing of pairs leaves less than a quarter of its pairs
/// of the limit breaks its rings as before rings were looked for.
fn drawn_in_pairs_order(order: Vec<usize>, position: &[usize], last: &[bool], pairs: Vec<(u32, u32)>, room: &mut usize) -> Vec<usize> {
    use std::cmp::Reverse;
    let n = order.len();
    // `order` holds each face once when each face's place in it is the place `position` gives.
    let agree = position.len() == n && last.len() == n && order.iter().enumerate().all(|(at, &k)| position.get(k) == Some(&at));
    if !agree || u32::try_from(pairs.len()).is_err() || pairs.iter().any(|&(back, front)| back as usize >= n || front as usize >= n) {
        return order;
    }
    // For each face, how many faces not drawn yet go before it, and the faces drawn after it.
    let mut waits = vec![0usize; n];
    for &(_, front) in &pairs {
        waits[front as usize] += 1;
    }
    let after = Lists::from_pairs(n, pairs.iter().map(|&(back, front)| (back as usize, front as usize)));
    drop(pairs);
    let mut ready: std::collections::BinaryHeap<Reverse<(usize, usize)>> =
        (0..n).filter(|&k| waits[k] == 0).map(|k| Reverse((position[k], k))).collect();
    // The faces drawn last, in `order`: each goes only after every face before it in `order`.
    let lasts: Vec<usize> = order.iter().copied().filter(|&k| last[k]).collect();
    let mut next_last = 0usize;
    let mut drawn = vec![false; n];
    let mut out = Vec::with_capacity(n);
    let mut first = 0usize;
    let mut rings: Option<RingFinder> = None;
    // For each face, how many faces not drawn yet go before it among the first `counted` of
    // `order`, which keeps up with the next face drawn last.
    let mut early = vec![0u32; n];
    let mut counted = 0usize;
    while out.len() < n {
        while lasts.get(next_last).is_some_and(|&k| drawn[k]) {
            next_last += 1;
        }
        let limit = lasts.get(next_last).map_or(usize::MAX, |&k| position[k]);
        while counted < limit.min(n) {
            if let Some(&back) = order.get(counted).filter(|&&back| !drawn[back]) {
                for &j in after.list(back) {
                    early[j as usize] += 1;
                }
            }
            counted += 1;
        }
        let k = match ready.peek() {
            Some(&Reverse((at, k))) if at < limit => {
                ready.pop();
                k
            }
            _ => {
                while order.get(first).is_some_and(|&k| drawn[k]) {
                    first += 1;
                }
                let Some(&next) = order.get(first) else { break };
                // The face drawn last goes in its turn, and so does a face that waits only for it or
                // faces after it: no face it waits for can go first. Any other face waits for a
                // face before the face drawn last: the group behind it gives up a face, while there
                // is room to look for one. The lists of the faces before each face take a step a
                // pair to make, which is not taken from `room`: they are made only when the room
                // left is at least a quarter of the pairs, so making them costs no more than four
                // times the room left.
                let mut released = None;
                let room_for_lists = rings.is_some() || room.saturating_mul(4) >= after.faces.len();
                if *room > 0 && position[next] < limit && early[next] > 0 && room_for_lists {
                    released = rings.get_or_insert_with(|| RingFinder::new(&after)).behind(next, &drawn, position, limit, room);
                }
                released.unwrap_or(next)
            }
        };
        if drawn[k] {
            continue;
        }
        drawn[k] = true;
        out.push(k);
        let was_counted = position[k] < counted;
        for &j in after.list(k) {
            let j = j as usize;
            waits[j] = waits[j].saturating_sub(1);
            if was_counted {
                early[j] = early[j].saturating_sub(1);
            }
            if waits[j] == 0 && !drawn[j] {
                ready.push(Reverse((position[j], j)));
            }
        }
    }
    out
}

/// A list of faces for each of some faces, all in one array: the faces after each face, or the
/// faces before it.
struct Lists {
    /// The list of face `k` is `faces[starts[k]..starts[k + 1]]`.
    starts: Vec<u32>,
    faces: Vec<u32>,
}

impl Lists {
    /// For each of `n` faces, the second faces of the `pairs` it is first in, in the order of
    /// `pairs`. There are fewer than 2^32 faces and pairs ([`drawn_in_pairs_order`] checks this);
    /// a pair with a face that is not one of the `n` is left out.
    fn from_pairs(n: usize, pairs: impl Iterator<Item = (usize, usize)> + Clone) -> Self {
        let pairs = pairs.filter(move |&(first, second)| first < n && second < n);
        let mut starts = vec![0u32; n + 1];
        for (first, _) in pairs.clone() {
            if let Some(count) = starts.get_mut(first + 1) {
                *count += 1;
            }
        }
        for k in 1..starts.len() {
            starts[k] += starts[k - 1];
        }
        let mut filled = starts.clone();
        let mut faces = vec![0u32; starts.last().map_or(0, |&end| end as usize)];
        for (first, second) in pairs {
            if let Some(at) = filled.get_mut(first) {
                if let Some(slot) = faces.get_mut(*at as usize) {
                    *slot = second as u32;
                }
                *at += 1;
            }
        }
        Lists { starts, faces }
    }

    /// The list of face `k`; none for a face that is not one of them.
    fn list(&self, k: usize) -> &[u32] {
        let (Some(&start), Some(&end)) = (self.starts.get(k), self.starts.get(k + 1)) else { return &[] };
        self.faces.get(start as usize..end as usize).unwrap_or_default()
    }

    /// Each list's faces and the face it is the list of, as pairs.
    fn pairs(&self) -> impl Iterator<Item = (usize, usize)> + Clone + '_ {
        (0..self.starts.len().saturating_sub(1)).flat_map(move |k| self.list(k).iter().map(move |&j| (k, j as usize)))
    }
}

#[cfg(test)]
thread_local! {
    /// The entries of the lists of faces before each face that [`RingFinder`] has read, counted
    /// where they are read, for tests to hold the reading to the room.
    pub(super) static LIST_ENTRIES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// No place among the faces reached, in [`RingFinder`].
const NONE: usize = usize::MAX;

/// Finds the ring behind a face for [`drawn_in_pairs_order`], and keeps its search from one stop to
/// the next.
///
/// Every index it holds is in range: the faces of its lists are faces of the pairs
/// [`drawn_in_pairs_order`] checked against the number of faces, which is the length of the
/// `drawn` and `position` it is given, and the places it keeps are places in its own lists.
struct RingFinder {
    /// For each face, the faces that go before it, lowest first.
    before: Lists,
    /// For each face, where its list in `before` now ends: the faces found drawn are dropped
    /// from it, and those left moved up.
    ends: Vec<u32>,
    /// For each face, its place in `reached`; [`NONE`] for a face not reached.
    marks: Vec<usize>,
    /// The faces reached, in the order reached. Every one is in a group not completed yet.
    reached: Vec<usize>,
    /// For each face reached, the earliest place in `reached` it leads back to.
    low: Vec<usize>,
    /// The path from the first face reached to the one being looked at.
    path: Vec<Step>,
    /// The `limit` the faces reached were reached under; `None` with none reached yet.
    limit: Option<usize>,
}

/// A face on the path of [`RingFinder`]: its place in `reached`, and the entry of its list being
/// looked at.
struct Step {
    place: usize,
    entry: usize,
}

impl RingFinder {
    /// A finder for the faces of `after`, the faces drawn after each face.
    fn new(after: &Lists) -> Self {
        let n = after.starts.len() - 1;
        let before = Lists::from_pairs(n, after.pairs().map(|(back, front)| (front, back)));
        let ends = before.starts.get(1..).unwrap_or_default().to_vec();
        RingFinder { before, ends, marks: vec![NONE; n], reached: vec![], low: vec![], path: vec![], limit: None }
    }

    /// The face to draw next when `start`, the first face not `drawn`, whose `position` is before
    /// `limit`, waits for a face. Of the faces that are not drawn and come before `limit`, those
    /// that go before `start` are followed back to the first group found whose faces wait for no
    /// other such face: a ring of faces that go before each other, or one face. The answer is the
    /// face of that group with the lowest `position`. Every face and every pair looked at takes
    /// one from `room`; `None` when it runs out.
    ///
    /// The faces are followed depth first, each face's faces before it lowest first, and the first
    /// strongly connected component completed is the group (Tarjan's algorithm, stopped there):
    /// it leads to no other component. The search is kept, less that group, and the next call
    /// goes on with it: the faces drawn since are the group's own and faces that waited for
    /// nothing else, and none of those is in a group with a face still on the path, so what the
    /// search knows of the faces left still holds. It starts afresh when `limit` moves, which
    /// brings in faces it passed over.
    fn behind(&mut self, start: usize, drawn: &[bool], position: &[usize], limit: usize, room: &mut usize) -> Option<usize> {
        if self.limit != Some(limit) {
            self.forget(0);
            self.limit = Some(limit);
        }
        // The end of the path may be drawn: faces that only waited for the last group.
        while let Some(place) = self.path.last().map(|step| step.place).filter(|&place| drawn[self.reached[place]]) {
            self.forget(place);
        }
        if self.reached.first() != Some(&start) {
            self.forget(0);
            if !self.reach(start, drawn, room) {
                return None;
            }
        }
        while let Some(step) = self.path.last_mut() {
            if *room == 0 {
                return None;
            }
            *room -= 1;
            let place = step.place;
            let face = self.reached[place];
            if step.entry < self.ends[face] as usize {
                let earlier = self.before.faces[step.entry] as usize;
                if drawn[earlier] || position[earlier] >= limit {
                    step.entry += 1;
                } else if self.marks[earlier] != NONE {
                    self.low[place] = self.low[place].min(self.marks[earlier]);
                    step.entry += 1;
                } else {
                    // The entry is passed once the faces behind it are looked at.
                    if !self.reach(earlier, drawn, room) {
                        return None;
                    }
                }
                continue;
            }
            // Every face before this one is looked at: it ends a group when it leads no further
            // back than itself.
            let leads = self.low[place];
            if leads == place {
                let found = self.reached[place..].iter().copied().min_by_key(|&face| position[face]);
                // The face before it on the path keeps its entry for this one, to look at what is
                // left of the group next time.
                self.forget(place);
                return found;
            }
            self.path.pop();
            if let Some(parent) = self.path.last_mut() {
                self.low[parent.place] = self.low[parent.place].min(leads);
                parent.entry += 1;
            }
        }
        None
    }

    /// Adds `face` to the faces reached and to the end of the path, at the start of its list, with
    /// the faces now `drawn` dropped from the list: a step from `room` for each face the list held,
    /// taken before the list is read. `false`, with `room` emptied and nothing read, when the list
    /// is longer than the room left.
    fn reach(&mut self, face: usize, drawn: &[bool], room: &mut usize) -> bool {
        let (start, end) = (self.before.starts[face] as usize, self.ends[face] as usize);
        let Some(left) = room.checked_sub(end - start) else {
            *room = 0;
            return false;
        };
        *room = left;
        let mut kept = start;
        for entry in start..end {
            let earlier = self.before.faces[entry];
            #[cfg(test)]
            LIST_ENTRIES_READ.with(|read| read.set(read.get() + 1));
            if !drawn[earlier as usize] {
                self.before.faces[kept] = earlier;
                kept += 1;
            }
        }
        // `kept` is no more than the end it replaces.
        self.ends[face] = kept as u32;
        let place = self.reached.len();
        self.marks[face] = place;
        self.path.push(Step { place, entry: start });
        self.low.push(place);
        self.reached.push(face);
        true
    }

    /// Takes out the faces reached from `place` on, and their part of the path.
    fn forget(&mut self, place: usize) {
        for face in self.reached.drain(place.min(self.reached.len())..) {
            self.marks[face] = NONE;
        }
        self.low.truncate(place);
        while self.path.last().is_some_and(|step| step.place >= place) {
            self.path.pop();
        }
    }
}

/// Whether face `a` is nearer the viewer than face `b` where their polygons overlap on the drawing,
/// measured at the middle of the overlap. `None` when they do not overlap, when either polygon is
/// not convex, when they are at the same depth there, or when comparing them takes more steps than are
/// left for 3D geometry ([`spend_geometry_work`]).
fn nearer_where_overlapping(a: &Placed, b: &Placed) -> Option<bool> {
    if !spend_geometry_work(OVERLAP_WORK) {
        return None;
    }
    let (pa, pb) = (a.plane?, b.plane?);
    let turn = convex(&b.outline)?;
    convex(&a.outline)?;
    let overlap = clip_convex(&a.outline, &b.outline, turn);
    let mid = centroid(&overlap)?;
    let (da, db) = (pa.depth_at(mid)?, pb.depth_at(mid)?);
    let tolerance = 1e-6 * (1.0 + da.abs().max(db.abs()));
    ((da - db).abs() > tolerance).then_some(da > db)
}

/// The sign of the turns of convex polygon `p` (`None` when it is not convex or has no area).
fn convex(p: &[Point]) -> Option<f64> {
    let n = p.len();
    let mut sign = 0.0;
    for i in 0..n {
        let (a, b, c) = (p[i], p[(i + 1) % n], p[(i + 2) % n]);
        let cross = (b - a).cross(c - b);
        if cross.abs() <= 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return None;
        }
    }
    (sign != 0.0).then_some(sign)
}

/// The part of polygon `subject` inside convex polygon `clip`, whose turns have sign `turn`
/// (Sutherland–Hodgman).
fn clip_convex(subject: &[Point], clip: &[Point], turn: f64) -> Vec<Point> {
    let mut out = subject.to_vec();
    for i in 0..clip.len() {
        if out.is_empty() {
            break;
        }
        let (e0, e1) = (clip[i], clip[(i + 1) % clip.len()]);
        let side = |p: Point| (e1 - e0).cross(p - e0) * turn;
        let input = std::mem::take(&mut out);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                out.push(p.lerp(q, t));
            }
        }
    }
    out
}

/// The centroid of polygon `p`, `None` when it has (almost) no area. It is measured from the
/// polygon's first point, so a small polygon far from the origin keeps its area.
fn centroid(p: &[Point]) -> Option<Point> {
    let origin = *p.first()?;
    let n = p.len();
    let (mut area, mut cx, mut cy) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (a, b) = (p[i] - origin, p[(i + 1) % n] - origin);
        let cross = a.x * b.y - b.x * a.y;
        area += cross;
        cx += (a.x + b.x) * cross;
        cy += (a.y + b.y) * cross;
    }
    (area.abs() > 1e-9).then(|| origin + Vec2::new(cx / (3.0 * area), cy / (3.0 * area)))
}

/// The most bounds comparisons [`draw_order`] makes; the fill walls it has not reached by then keep
/// their depths.
const MAX_OVERLAP_CHECKS: usize = 4_000_000;

/// The order faces `faces` are drawn in, back to front, as indices into `faces`: by depth (faces
/// at the same depth in the order given), except that with `sealed` (solids with caps) a side face
/// of a shape's fill turned toward the viewer is drawn before each face of the same shape's
/// covering strokes ([`Paints::Stroke`]), turned toward the viewer, whose bounds overlap its own.
/// Such a stroke's closed solid holds the fill's walls, so they never show and can be drawn under
/// any other face. A shape's fill faces and the faces of its other strokes then go in the order of
/// their depths where they overlap ([`local_order`]).
fn draw_order(faces: &[Placed], sealed: bool) -> Vec<usize> {
    // Each face's depth to sort by, and whether it was moved before a stroke face at that depth.
    let mut keys: Vec<(f64, bool)> = faces.iter().map(|f| (f.depth, false)).collect();
    if sealed {
        // The stroke faces turned toward the viewer of each shape, nearest last.
        let mut strokes: Vec<Vec<&Placed>> = vec![];
        for f in faces.iter().filter(|f| f.paints == Paints::Stroke && !f.away) {
            if strokes.len() <= f.member {
                strokes.resize_with(f.member + 1, Vec::new);
            }
            strokes[f.member].push(f);
        }
        for list in &mut strokes {
            list.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        }
        let overlap = |a: &Rect, b: &Rect| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
        let mut checks = 0usize;
        for (f, key) in faces.iter().zip(&mut keys) {
            if f.paints != Paints::Fill || !f.side || f.away {
                continue;
            }
            let Some(list) = strokes.get(f.member).filter(|l| !l.is_empty()) else { continue };
            for s in list.iter().take_while(|s| s.depth <= f.depth) {
                if checks >= MAX_OVERLAP_CHECKS || !spend_geometry_work(1) {
                    break;
                }
                checks += 1;
                if overlap(&s.bounds, &f.bounds) {
                    *key = (s.depth, true);
                    break;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..faces.len()).collect();
    // A stable sort: faces at the same depth keep the order of the appearance, and a fill's side
    // face moved to a stroke face's depth goes before it.
    order.sort_by(|&a, &b| keys[a].0.total_cmp(&keys[b].0).then(keys[b].1.cmp(&keys[a].1)));
    local_order(faces, order)
}

/// The order, back to front, of the faces of one or more Revolve surfaces `faces`, given back to
/// front by depth: each face's polygon on the drawing, its plane and its depth. When two
/// overlapping faces are drawn the wrong way round for their depths where they overlap, every pair
/// of overlapping faces with a convex polygon and a plane goes in the order of its depths there,
/// the face nearer the viewer after the other ([`local_order`]), and each step draws the face that
/// comes first in the given order of those whose faces before are drawn, so a face without a plane
/// or a convex polygon can also move. Faces that lie in front of one another in a ring give up one
/// of the ring's own faces ([`drawn_in_pairs_order`]). Otherwise the order given.
pub(crate) fn surface_order<'a>(faces: impl IntoIterator<Item = (&'a [Point], Option<DepthPlane>, f64)>) -> Vec<usize> {
    let placed: Vec<Placed> = faces
        .into_iter()
        .map(|(points, plane, depth)| {
            let local = plane.is_some() && convex(points).is_some();
            // Every face counts as one of a stroke's on one shape, so each overlapping pair is compared.
            Placed {
                depth,
                side: true,
                away: false,
                bounds: polygon_bounds(points),
                member: 0,
                paints: Paints::Other,
                outline: if local { points.to_vec() } else { vec![] },
                plane: plane.filter(|_| local),
            }
        })
        .collect();
    let order = (0..placed.len()).collect();
    local_order(&placed, order)
}

/// `shapes`, the members of group or layer `n`, reshaped by the visible geometry effects `before`
/// its Revolve, each about the bounds of all of them, with the gradients and patterns that paint
/// them ([`carried::reshape`]). Places fitted frame gradients for the solid faces.
pub(crate) fn reshape_members(n: &Node, before: &[Effect], shapes: &mut Vec<Profile>) {
    carried::reshape(before, shapes, &GeomContext::of(n), Room::of(n, crate::REVOLVE));
    carried::pin_frames(shapes);
}

/// A 3D effect's shadow and its surfaces ([`art_for`]).
type ShadowAndSurfaces = (Vec<Arc<Node>>, Vec<Arc<Node>>);

/// The 3D art of one effect `fx` on `path` (already through the effects before it).
/// Rotate turns every fill and stroke, each in its own paint. Extrude & Bevel and Inflate build a
/// solid from the path for the top visible fill and one from the outline of each visible stroke,
/// each in its own paint. When every one is opaque with normal blending, their faces are drawn in
/// one back-to-front order, a solid color under colored lights included up to
/// [`MAX_FACE_COMPOSITES`] facets (where depths tie, as
/// for the caps turned toward the viewer, in the order of the appearance, and with caps, a shape's
/// fill walls before the faces of its covering strokes that overlap them, and its fill's faces and
/// its other strokes' faces, cut where they pass through each other ([`cut_stroke_faces`]), in the
/// order of their depths where they overlap: [`draw_order`]), the
/// faces of a solid in a gradient with transparent stops in runs that carry its opacity mask
/// ([`in_runs`]);
/// otherwise each solid is a surface of its own, in that order. A member's opacity mask and
/// blending mode, and those of a group it is in, apply to the surfaces of the members it holds
/// ([`masked`]). The art comes in two parts: the effect's shadow ([`cast_shadow`], none with it
/// off), cast from the faces the solids drawn kept ([`cast_built`]), to be drawn behind every
/// surface of the object, and the surfaces. Rendered opaque Normal solids keep their shadows in
/// one image unless `apart` separates an item effect's plane, with the same plan in every build.
fn art_for(
    doc: Option<&Document>,
    n: &Node,
    effects: &[Effect],
    shapes: &[Profile],
    build: Build,
    apart: bool,
    warning: &mut Option<String>,
) -> Option<ShadowAndSurfaces> {
    let (fx, later) = effects.split_first()?;
    if build == Build::Check && !crate::renders_image(fx) {
        return Some((vec![], vec![]));
    }
    // In wireframe mode the effect draws the edges of the faces it builds, with no shadow.
    if wireframe::renders_wireframe(fx) {
        return Some((vec![], wireframe::wire_surfaces(n.id, fx, shapes)?));
    }
    let p = crate::merged_params(&fx.id, &fx.params);
    // Rendered, the solids' image, with the shadows of every light on the solids and on the shadow
    // plane; the shaded faces when it can't be made, and for vector measurements.
    if build != Build::Vector
        && let Some(settings) = wireframe::render_settings(&fx.id, &p).map(|s| build.settings(s))
    {
        let image = if rendered::reshapes_paths_only(later) {
            Err(rendered::PATHS_ONLY.into())
        } else if mapped_graphics(&p).is_empty() && rendered::takes(drawn_items(&fx.id, shapes), has_masks(shapes)) {
            meshes_for(None, fx, shapes, &mut 0, MAX_MESH_TRIANGLES, true).and_then(|meshes| {
                let lighting = rendered::lighting(&fx.id, &p);
                let lighting = match cast_shadow_with(&fx.id, &p, shapes, rendered::plane_settings(&p, &lighting))? {
                    Some((caster, shadow, cast)) => {
                        let faces: Vec<std::ops::Range<usize>> = cast.iter().map(|c| c.2.clone()).collect();
                        rendered::with_receiver(lighting, &caster, shadow, &faces)
                    }
                    None => lighting,
                };
                match build {
                    Build::Bounds => rendered::bounds_art_apart(doc, n.id, &lighting, &meshes, settings, apart).map(Some),
                    Build::Draw | Build::Draft | Build::DrawImage | Build::DraftImage => {
                        rendered::art_apart(doc, n.id, &lighting, &meshes, settings, apart).map(Some)
                    }
                    _ => rendered::art(doc, n.id, &lighting, &meshes, settings, apart, true).map(|art| art.map(|art| (vec![], art))),
                }
            })
        } else {
            Err(rendered::OPAQUE_ONLY.into())
        };
        let image = rendered::reported(image, warning);
        if build == Build::Check || build.gives_up(warning) {
            return Some((vec![], vec![]));
        }
        // The shadow plane's images go behind every surface, as the shaded faces' shadow does.
        if let Some((plane, image)) = image {
            return Some((plane, vec![image]));
        }
    }
    let cast = casts_shadow(&fx.id, &p);
    let (art, built) = surfaces_for(doc, n, fx, shapes, cast)?;
    // A shadow past the limits draws the source path, as a solid past them does; commands report
    // the error ([`validate_solid_in`]).
    let shadow = if cast { cast_built(&fx.id, &p, shapes, built) } else { Ok(None) };
    let shadow = match shadow.ok()? {
        Some((caster, settings, cast)) => shadow::scoped_art(n.id, &caster, settings, cast, has_masks(shapes)),
        None => vec![],
    };
    Some((shadow, art))
}

/// The shadow [`art_for`] draws for effect `fx` on `shapes` behind the surfaces of object `id`:
/// none with the shadow off or in wireframe mode, and an error when it is past the limits.
pub(crate) fn shadow_for(id: NodeId, fx: &Effect, shapes: &[Profile]) -> Result<Vec<Arc<Node>>, String> {
    if wireframe::renders_wireframe(fx) {
        return Ok(vec![]);
    }
    Ok(match cast_shadow(&fx.id, &crate::merged_params(&fx.id, &fx.params), shapes)? {
        Some((caster, settings, cast)) => shadow::scoped_art(id, &caster, settings, cast, has_masks(shapes)),
        None => vec![],
    })
}

/// What the shadow of the solids [`surfaces_for`] builds for effect `id` with parameters `p` on
/// `shapes` is cast from, on one plane: the faces of every solid, the shadow's settings and the
/// faces of each solid of visible art with its member's scopes and ink. `None` with the shadow
/// off, for Extrude & Bevel (Classic) and Rotate (Classic) or with no shapes. A stroke's solid that is not built (past
/// the limits) casts nothing, as it draws nothing; any other solid that is not built is an error.
/// When a member's opacity mask or blending mode applies to its solids ([`masked`]), it applies to
/// the part of the shadow they cast too ([`shadow::scoped_art`]).
fn cast_shadow<'a>(id: &str, p: &Value, shapes: &'a [Profile]) -> Result<Option<Cast<'a>>, String> {
    cast_shadow_with(id, p, shapes, shadow::options(p))
}

/// [`cast_shadow`] with the shadow settings `settings` in place of those of `p`.
fn cast_shadow_with<'a>(
    id: &str,
    p: &Value,
    shapes: &'a [Profile],
    settings: Option<vectorcraft_three_d::Shadow>,
) -> Result<Option<Cast<'a>>, String> {
    if id == CLASSIC_EXTRUDE || id == CLASSIC_ROTATE {
        return Ok(None);
    }
    let (Some(settings), Some(b)) = (settings, union_bounds(shapes)) else { return Ok(None) };
    let view = view_options(p);
    let mut caster = vectorcraft_three_d::ShadowCaster::new();
    // The faces each solid of visible art added, with its member's scopes and its ink (opacity
    // and blending mode), in order. A fill or stroke (or member) that is fully transparent, or whose
    // opacity is not a finite number, casts nothing and does not place the plane ([`shadow::Ink::casts`]).
    let mut cast: Vec<shadow::Cast> = vec![];
    let ink = |item: &AppearanceItem, member: f32| {
        let (_, opacity, blend) = paint_of(item, member);
        shadow::Ink { opacity, blend }
    };
    if id == ROTATE {
        for s in shapes {
            for item in s.items.iter().filter(|i| ink(i, s.opacity).casts()) {
                let (area, rule) = region(&s.path, s.rule, item);
                #[cfg(test)]
                SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
                let faces = caster.plane(&area, rule, b, view)?;
                cast.push((s.scopes.as_slice(), ink(item, s.opacity), faces));
            }
        }
    } else {
        let (parts, bounds) = beveled_parts(id, p, shapes, b);
        let inks: Vec<shadow::Ink> = parts.iter().map(|(item, member, ..)| ink(item, *member)).collect();
        // Inflate's eye is placed for every shape together, as the solids are.
        let added: Vec<Result<std::ops::Range<usize>, String>> = if id == INFLATE {
            let shapes: Vec<(&PathData, FillRule)> = parts.iter().map(|(_, _, area, rule, ..)| (area, *rule)).collect();
            let casts: Vec<bool> = inks.iter().map(|i| i.casts()).collect();
            #[cfg(test)]
            SOLIDS_BUILT.with(|n| n.set(n.get() + shapes.len()));
            #[cfg(test)]
            SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + casts.iter().filter(|c| **c).count()));
            caster.inflate(&shapes, &casts, bounds, inflate_options(p), view)
        } else {
            let mut added = vec![];
            for ((_, _, area, rule, _, _, upright_holes), ink) in parts.iter().zip(&inks) {
                let options = Extrude { upright_holes: *upright_holes, ..extrude_options(p) };
                #[cfg(test)]
                SOLIDS_BUILT.with(|n| n.set(n.get() + usize::from(ink.casts())));
                #[cfg(test)]
                SOLID_GEOMETRY_BUILT.with(|n| n.set(n.get() + usize::from(ink.casts())));
                added.push(if ink.casts() { caster.extrude(area, *rule, bounds, options, view) } else { Ok(0..0) });
            }
            added
        };
        for (((item, _, _, _, scopes, ..), ink), faces) in parts.iter().zip(inks).zip(added) {
            if !ink.casts() {
                continue;
            }
            // A stroke whose own solid is past the limits is left out; past the shadow's limit for
            // all the solids together, the shadow is refused.
            let faces = match faces {
                Ok(faces) => faces,
                Err(e) if matches!(item, AppearanceItem::Stroke(_)) && e != vectorcraft_three_d::TOO_COMPLEX_SHADOW => continue,
                Err(e) => return Err(e),
            };
            cast.push((*scopes, ink, faces));
        }
    }
    Ok(Some((caster, settings, cast)))
}

/// [`cast_shadow`] from `built`, the faces the solids drawn kept ([`surfaces_for`] with its shadow
/// cast), one entry for each solid in the order they are built: for Rotate each fill and stroke of
/// each shape, otherwise each part ([`solid_parts`]). No solid is built here: an entry with no faces
/// (a stroke's solid left out of the art, past its own limits) casts nothing, as it draws nothing.
/// Only `built` of another length than the solids is cast as [`cast_shadow`] casts it.
fn cast_built<'a>(id: &str, p: &Value, shapes: &'a [Profile], built: Vec<Option<SolidFaces>>) -> Result<Option<Cast<'a>>, String> {
    if id == CLASSIC_EXTRUDE || id == CLASSIC_ROTATE {
        return Ok(None);
    }
    let (Some(settings), Some(b)) = (shadow::options(p), union_bounds(shapes)) else { return Ok(None) };
    let mut caster = vectorcraft_three_d::ShadowCaster::new();
    let mut cast: Vec<shadow::Cast> = vec![];
    let ink = |item: &AppearanceItem, member: f32| {
        let (_, opacity, blend) = paint_of(item, member);
        shadow::Ink { opacity, blend }
    };
    if id == ROTATE {
        let items: Vec<(&Profile, &AppearanceItem)> = shapes.iter().flat_map(|s| s.items.iter().map(move |item| (s, item))).collect();
        if items.len() != built.len() {
            return cast_shadow(id, p, shapes);
        }
        for ((s, item), kept) in items.into_iter().zip(built) {
            let ink = ink(item, s.opacity);
            if !ink.casts() {
                continue;
            }
            let Some(kept) = kept else { continue };
            cast.push((s.scopes.as_slice(), ink, caster.add_solid(kept)?));
        }
        return Ok(Some((caster, settings, cast)));
    }
    let (parts, _) = solid_parts(shapes, b);
    if parts.len() != built.len() {
        return cast_shadow(id, p, shapes);
    }
    for ((item, member, _, _, scopes, ..), kept) in parts.iter().zip(built) {
        let ink = ink(item, *member);
        // A fully transparent solid, or a stroke's solid left out of the art, casts nothing.
        let Some(kept) = kept.filter(|_| ink.casts()) else { continue };
        // A stroke whose own solid is past the limits is left out; past the shadow's limit for all
        // the solids together, the shadow is refused.
        let faces = match caster.add_solid(kept) {
            Ok(faces) => faces,
            Err(e) if matches!(item, AppearanceItem::Stroke(_)) && e != vectorcraft_three_d::TOO_COMPLEX_SHADOW => continue,
            Err(e) => return Err(e),
        };
        cast.push((*scopes, ink, faces));
    }
    Ok(Some((caster, settings, cast)))
}

/// The faces a shadow is cast from, its settings, and the faces of each solid of visible art with
/// its member's scopes and ink ([`cast_shadow`]).
type Cast<'a> = (vectorcraft_three_d::ShadowCaster, vectorcraft_three_d::Shadow, Vec<shadow::Cast<'a>>);

/// The graphics of a 3D effect with parameters `p`, drawn on its faces ([`graphics::face_art`]):
/// for each planar face with a graphic, the art and the face. `caps` are the faces the viewer sees
/// of the ends of the object's solids, each with its end; `bounds` are the bounds the solids were
/// built with; `opacity` is the opacity of the fill or stroke those solids are painted with, which
/// the graphics take too. Every call for one effect shares the drawn path element count and the
/// symbol art ([`graphics::face_art`]).
fn graphic_art(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    (effect, p): (&str, &Value),
    bounds: Rect,
    caps: &[&Facet],
    opacity: f32,
    (elements, dropped): (&mut usize, &mut bool),
) -> Vec<(PlanarFace, Arc<Node>)> {
    let list = graphics::mapped_graphics(p);
    if list.is_empty() || !takes_graphics(effect) {
        return vec![];
    }
    let view = view_options(p);
    PlanarFace::ALL
        .into_iter()
        .filter_map(|face| {
            let on: Vec<&Facet> = caps.iter().copied().filter(|f| f.end == Some(face)).collect();
            let map = if effect == ROTATE {
                vectorcraft_three_d::plane_face_map(bounds, view)
            } else {
                vectorcraft_three_d::extrude_face_map(bounds, extrude_options(p), view, face)
            }?;
            match graphics::face_art(symbols, id, &list, (face, &map), bounds.center(), &on, elements) {
                Ok(art) => art.map(|mut art| {
                    art.opacity *= opacity;
                    (face, Arc::new(art))
                }),
                Err(()) => {
                    *dropped = true;
                    None
                }
            }
        })
        .collect()
}

/// A solid (a fill's or a stroke's) with ends the viewer sees: the index of its surface, its
/// member, the ends, the opacity and blending mode of its fill or stroke, and whether its surface
/// carries an opacity mask (a gradient's transparency under a colored light, [`surface`]).
struct Filled {
    at: usize,
    member: usize,
    caps: Vec<Facet>,
    opacity: f32,
    blend: BlendMode,
    masked: bool,
}

/// Does a surface in `paint` carry an opacity mask ([`surface`])?
fn masks_surface(paint: &Paint, colored: bool) -> bool {
    colored && crate::lighting::opaque_paint(paint).1.is_some()
}

/// A graphic of [`placed_graphics`]: the index of the first surface of the solids that share it,
/// the index of the surface it is drawn right after, its face and its art.
type Placement = (usize, usize, PlanarFace, Arc<Node>);

/// What decides whether a solid shares its graphics with the one before it: its member, the opacity and
/// blending mode of its fill or stroke, and whether its surface carries an opacity mask.
struct GraphicLook {
    member: usize,
    opacity: f32,
    blend: BlendMode,
    masked: bool,
}

/// `solids`, in the order they are drawn, as the runs that share their graphics. Solids whose fills or
/// strokes differ in opacity or blending mode get graphics of their own, each drawn as its fill or stroke
/// is. One member's solids share their graphics whether or not their surfaces carry an opacity mask, and
/// each graphic takes the mask of the surface it is drawn after ([`with_graphics`]). Solids of different
/// members share them only when neither surface carries a mask, and not with `per_member`. A solid joins
/// only the run of the solid before it, so a graphic is never drawn past a solid painted between.
fn graphic_runs<T>(solids: impl IntoIterator<Item = T>, per_member: bool, look: impl Fn(&T) -> GraphicLook) -> Vec<Vec<T>> {
    let mut solids = solids.into_iter();
    let Some(first) = solids.next() else { return vec![] };
    let mut run_look = look(&first);
    let mut member = Some(run_look.member);
    let mut run = vec![first];
    let mut runs = vec![];
    for solid in solids {
        let own = look(&solid);
        // A mask permits sharing only when every solid in the run comes from the same member.
        let same_member = member == Some(own.member);
        let shares = same_member || !per_member && !run_look.masked && !own.masked;
        if shares && own.opacity == run_look.opacity && own.blend == run_look.blend {
            if !same_member {
                member = None;
            }
            run_look.masked |= own.masked;
            run.push(solid);
        } else {
            runs.push(std::mem::replace(&mut run, vec![solid]));
            member = Some(own.member);
            run_look = own;
        }
    }
    runs.push(run);
    runs
}

/// The graphics of the solids `filled` ([`graphic_art`]), each with the index of the surface it is
/// drawn right after (the last of those solids holding its face) and its face. Solids in a run
/// with the same opacity and blending mode share their graphics, one on each face. With
/// `per_member` (a member's opacity mask or blending mode applies to its surfaces) each member's
/// solids get graphics of their own, clipped to that member's caps, so they stay in that member's
/// scopes. All the groups share limits on the path elements drawn and the work of reading symbols.
fn placed_graphics(
    symbols: &mut SymbolArt<'_>,
    id: NodeId,
    effect: (&str, &Value),
    bounds: Rect,
    filled: &[Filled],
    per_member: bool,
    dropped: &mut bool,
) -> Vec<Placement> {
    let look = |f: &&Filled| GraphicLook { member: f.member, opacity: f.opacity, blend: f.blend, masked: f.masked };
    let groups = graphic_runs(filled, per_member, look);
    let mut out = vec![];
    let mut elements = 0usize;
    for group in groups {
        let caps: Vec<&Facet> = group.iter().flat_map(|f| &f.caps).collect();
        let first = group.first().map_or(0, |f| f.at);
        let opacity = group.first().map_or(1.0, |f| f.opacity);
        let blend = group.first().map_or(BlendMode::Normal, |f| f.blend);
        for (face, mut art) in graphic_art(symbols, id, effect, bounds, &caps, opacity, (&mut elements, dropped)) {
            if let Some(f) = group.iter().rev().find(|f| f.caps.iter().any(|c| c.end == Some(face))) {
                Arc::make_mut(&mut art).blend = blend;
                out.push((first, f.at, face, art));
            }
        }
    }
    out
}

/// The ends of `facets` that the viewer sees, as the graphics on them are drawn: a surface painted
/// with `paint`, a pattern, takes no material highlight ([`surface_with_parts`]), so neither do
/// its caps' graphics.
fn graphic_caps(facets: &[Facet], paint: &Paint) -> Vec<Facet> {
    let pattern = matches!(paint, Paint::Pattern { .. });
    seen_ends(facets).cloned().map(|cap| if pattern { Facet { highlight: None, ..cap } } else { cap }).collect()
}

/// One solid's surface as [`surfaces_for`] builds it: its faces' depths, its art, its member's
/// scopes, for each face the end of a solid it is, when the viewer sees it, and the mapped art over its
/// faces.
type BuiltSurface<'s> = (Vec<Placed>, Node, &'s [Scope], Vec<Option<PlanarFace>>, Over);

/// A built surface drawn whole, with the art over its faces and with its faces over an underlay of
/// themselves when `seal` ([`underlaid_surface`]).
fn whole_surface<'s>(id: NodeId, (_, s, scopes, _, over): BuiltSurface<'s>, seal: bool) -> (&'s [Scope], Arc<Node>) {
    (scopes, Arc::new(over.whole(id, s, |s| underlaid_surface(id, s, seal))))
}

/// `surfaces` (those from index `first`) drawn whole, each with its scopes, and the graphics `arts`
/// ([`placed_graphics`]) of those surfaces each right after its surface, with that surface's scopes
/// and its opacity mask (a gradient's transparency), so a graphic is hidden where its cap is.
fn with_graphics<'s>(surfaces: Vec<(&'s [Scope], Arc<Node>)>, first: usize, arts: &[Placement]) -> Vec<(&'s [Scope], Arc<Node>)> {
    let mut out = Vec::with_capacity(surfaces.len() + arts.len());
    for (k, (scopes, s)) in surfaces.into_iter().enumerate() {
        let mask = s.extras().mask.clone();
        out.push((scopes, s));
        out.extend(arts.iter().filter(|(_, at, ..)| *at == first + k).map(|(.., art)| {
            let mut art = art.clone();
            if let Some(mask) = &mask {
                Arc::make_mut(&mut art).extras_mut().mask = Some(mask.clone());
            }
            (scopes, art)
        }));
    }
    out
}

/// The ends of `f` the viewer sees, for a fill's solid or a stroke's: where its graphics go.
fn seen_ends(f: &[Facet]) -> impl Iterator<Item = &Facet> {
    f.iter().filter(|f| f.end.is_some() && !f.away)
}

/// [`art_for`] without the shadow: the solids' surfaces, with the graphics mapped onto their planar
/// faces drawn right after the last of the solids' surfaces that holds that face. With `cast`, each
/// solid built also keeps the faces its shadow is cast from, from the same build, in the order the
/// solids are built ([`cast_built`]); `None` for a stroke's solid left out of the art. Inflate draws
/// graphics on the membrane pieces of each solid, even at zero volume, under that solid's opacity
/// mask. If that build fails or drops graphics, it falls back to planar placement via [`placed_graphics`].
fn surfaces_for(doc: Option<&Document>, n: &Node, fx: &Effect, shapes: &[Profile], cast: bool) -> Option<SurfacesAndFaces> {
    let p = crate::merged_params(&fx.id, &fx.params);
    let mut symbols = SymbolArt::new(doc);
    if fx.id == INFLATE && doc.is_some() && !mapped_graphics(&p).is_empty() {
        let mut dropped = false;
        if let Some(built) = surfaces_with(&mut symbols, n, fx, shapes, cast, true, &mut dropped).filter(|_| !dropped) {
            return Some(built);
        }
    }
    surfaces_with(&mut symbols, n, fx, shapes, cast, false, &mut false)
}

/// [`surfaces_for`], with `membrane` building Inflate's solids with their front and puffed back
/// carrying the graphics ([`built_solids_cast`]), and setting `dropped` when those graphics, or the
/// graphics on Extrude & Bevel's side or a planar cap, or mapped art, are past their limits and are omitted, or
/// when the painted surfaces that carry them can't be built. `None` with `dropped` left as it was
/// means that nothing is painted.
fn surfaces_with(
    symbols: &mut SymbolArt<'_>,
    n: &Node,
    fx: &Effect,
    shapes: &[Profile],
    cast: bool,
    membrane: bool,
    dropped: &mut bool,
) -> Option<SurfacesAndFaces> {
    let b = union_bounds(shapes)?;
    let p = crate::merged_params(&fx.id, &fx.params);
    let classic = fx.id == CLASSIC_EXTRUDE || fx.id == CLASSIC_ROTATE;
    let colored = !classic && (view_options(&p).has_colored_lights() || view_options(&p).shades_material());
    let masks = has_masks(shapes);
    // The paint copies of every solid together: past the allowance the source path is drawn.
    let mut paint_bytes = 0usize;
    // The caps are copied only when the effect has graphics to draw on them.
    let graphics_on = !classic && takes_graphics(&fx.id) && !mapped_graphics(&p).is_empty();
    if is_plane(&fx.id) {
        // Every part turns about the centre of the object's own bounds (a group's members about
        // the centre of theirs), so they stay together.
        let mut out = vec![];
        let mut filled = vec![];
        let mut built = vec![];
        for (member, s) in shapes.iter().enumerate() {
            for item in &s.items {
                let (paint, opacity, blend) = paint_of(item, s.opacity);
                let (area, rule) = region(&s.path, s.rule, item);
                #[cfg(test)]
                SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
                let (f, faces) = facets_and_faces(ROTATE, &area, rule, b, &p, cast, 0.0).inspect_err(|_| *dropped = true).ok()?;
                built.push(faces);
                if !crate::revolve::paint_copies_add(&mut paint_bytes, facet_copies(&f, &paint, colored), &paint) {
                    *dropped = true;
                    return None;
                }
                if graphics_on {
                    let caps = graphic_caps(&f, &paint);
                    if !caps.is_empty() {
                        filled.push(Filled { at: out.len(), member, caps, opacity, blend, masked: masks_surface(&paint, colored) });
                    }
                }
                let art = if classic {
                    classic::surface(n, &f, &paint, (opacity, blend), &p, None).0
                } else {
                    surface(n, f, &paint, opacity, blend, colored, false)
                };
                out.push((s.scopes.as_slice(), Arc::new(art)));
            }
        }
        let arts = placed_graphics(symbols, n.id, (ROTATE, &p), b, &filled, masks, dropped);
        let out = with_graphics(out, 0, &arts);
        return Some((if masks { masked(n.id, out) } else { out.into_iter().map(|(_, s)| s).collect() }, built));
    }
    let (parts, bounds) = beveled_parts(&fx.id, &p, shapes, b);
    // The graphics on Extrude & Bevel's side go once, on the side of the solid with the longest
    // outline, whose pieces are built carrying where they lie on it.
    let carrier = if graphics_on { side_carrier(&fx.id, &p, &parts, bounds) } else { None };
    let mut solids = vec![];
    let mut built = vec![];
    // With mapped art, each solid's place among the object's numbered surfaces: the surfaces are
    // counted through the parts in order, those of a part whose solid is left out too.
    let mut map_art = MapArt::of(symbols.document(), &fx.id, &p).filter(|_| fx.id == CLASSIC_EXTRUDE);
    let mut layouts: Vec<SolidLayout> = vec![];
    let mut surfaces_before = 0usize;
    let made = built_solids_cast(&fx.id, &p, &parts, bounds, object_face_limit(), cast, membrane, carrier);
    for (k, ((item, opacity, area, rule, scopes, member, upright_holes), f)) in parts.iter().zip(made).enumerate() {
        let item: &AppearanceItem = item;
        let layout = map_art.as_ref().map(|_| {
            let options = Extrude { upright_holes: *upright_holes, ..classic_extrude_options(&p) };
            let surfaces = vectorcraft_three_d::extrude_surfaces(area, *rule, bounds, options).unwrap_or_default();
            let first = surfaces_before;
            surfaces_before += surfaces.len();
            SolidLayout { first, surfaces, ends: Some(SolidEnds::Extrude(Box::new((bounds, options, view_options(&p))))) }
        });
        match f {
            Ok(Some((f, _))) if !crate::revolve::paint_copies_add(&mut paint_bytes, facet_copies(&f, paint_ref(item), colored), paint_ref(item)) => {
                *dropped = true;
                return None;
            }
            Ok(Some((f, faces))) => {
                solids.push((item, *opacity, *scopes, f, *member));
                layouts.extend(layout);
                built.push(faces);
            }
            // A stroke's outline past the limits is left out; the fill's solid still draws. Built
            // with the graphics' pieces, a stroke past the limits draws without the graphics, and
            // the side's graphics on that outline are not drawn.
            Ok(None) => {
                built.push(None);
                *dropped |= membrane || carrier == Some(k);
            }
            // A loaded file or a shape edited past the limits (its own, or those of the object's
            // solids together) keeps drawing its source path instead of failing the frame;
            // commands validate the same evaluator and report its errors.
            Err(_) => {
                *dropped = true;
                return None;
            }
        }
    }
    // Every face becomes art of its own next.
    if solids.is_empty() || !spend_face_work(solids.iter().map(|(.., f, _)| f.len()).sum()) {
        *dropped |= !parts.is_empty();
        return None;
    }
    let opaque = solids.iter().all(|(item, member, _, _, _)| {
        let (_, opacity, blend) = paint_of(item, *member);
        opacity >= 1.0 && blend == BlendMode::Normal
    });
    let closed = |shape: usize| shapes.get(shape).is_some_and(|s| holds_edge(&fx.id, &s.path));
    // A solid color under colored lights with smooth shading draws as one composite of its facets
    // ([`surface`]) unless its facets go in one order with other solids' faces. They do while all
    // such facets together number at most MAX_FACE_COMPOSITES.
    let composite = |item: &AppearanceItem, f: &[Facet]| composites_facets(f, paint_ref(item), colored);
    let colored_faces: usize = solids.iter().filter(|(item, _, _, f, _)| composite(item, f)).map(|(.., f, _)| f.len()).sum();
    let split = colored_faces <= MAX_FACE_COMPOSITES;
    // The faces are drawn in one order (below) when every solid is opaque and blends normally and
    // no composite draws a surface whole. Under a member's opacity mask or blending, each member's
    // faces go in one order of their own when its fills and strokes are opaque, blend normally,
    // carry no opacity mask and are not composites.
    let one_order = opaque && (split || !solids.iter().any(|(item, _, _, f, _)| composite(item, f)));
    let shape_order: Vec<bool> = (0..shapes.len())
        .map(|shape| {
            solids.iter().filter(|s| s.4 == shape).all(|(item, member, _, f, _)| {
                let (paint, opacity, blend) = paint_of(item, *member);
                opacity >= 1.0 && blend == BlendMode::Normal && !masks_surface(&paint, colored) && (split || !composite(item, f))
            })
        })
        .collect();
    let ordered = |shape: usize| if masks { shape_order.get(shape).copied().unwrap_or(false) } else { one_order };
    // The solids whose faces share one order with another solid's: every solid in the one order of
    // the object, or of its member under a mask. A lone solid draws its facets in their own order,
    // so a solid color under colored lights stays one composite there ([`surface`]).
    let shared: Vec<bool> =
        (0..shapes.len()).map(|shape| ordered(shape) && solids.iter().filter(|s| !masks || s.4 == shape).nth(1).is_some()).collect();
    if solids.iter().any(|s| ordered(s.4)) {
        // A stroke face that passes through a fill wall or another stroke's face is cut where it
        // does. The pieces count against the limits as the faces did: cutting stops before the
        // faces pass object_face_limit() or their paint copies pass the allowance, so an effect that
        // draws uncut still draws.
        let counts: Vec<usize> = solids.iter().map(|(.., f, _)| f.len()).collect();
        let room = cut_room(solids.iter().map(|(item, ..)| *item), counts.iter().sum(), paint_bytes);
        let mut cuts: Vec<(Paints, usize, &mut Vec<Facet>)> = solids
            .iter_mut()
            .filter(|(.., shape)| ordered(*shape))
            .map(|(item, _, _, f, shape)| (Paints::of(item, closed(*shape)), *shape, f))
            .collect();
        cut_stroke_faces(&mut cuts, room);
        for ((item, _, _, f, _), before) in solids.iter().zip(counts) {
            let added = f.get(before..).unwrap_or_default();
            if !crate::revolve::paint_copies_add(&mut paint_bytes, facet_copies(added, paint_ref(item), colored), paint_ref(item)) {
                *dropped = true;
                return None;
            }
        }
    }
    let arts = if !graphics_on {
        vec![]
    } else {
        let filled: Vec<Filled> = solids
            .iter()
            .enumerate()
            .filter_map(|(at, (item, member, _, f, shape))| {
                let (paint, opacity, blend) = paint_of(item, *member);
                let caps = graphic_caps(f, &paint);
                let masked = masks_surface(&paint, colored);
                (!caps.is_empty()).then_some(Filled { at, member: *shape, caps, opacity, blend, masked })
            })
            .collect();
        placed_graphics(symbols, n.id, (&fx.id, &p), bounds, &filled, masks, dropped)
    };
    // With the pieces of the cuts, solid colors under colored lights past MAX_FACE_COMPOSITES draw
    // as one composite each, so their surfaces draw whole (below).
    let split =
        split && solids.iter().filter(|(item, _, _, f, _)| composite(item, f)).map(|(.., f, _)| f.len()).sum::<usize>() <= MAX_FACE_COMPOSITES;
    let members: Vec<usize> = solids.iter().map(|s| s.4).collect();
    // Whether mapped art that is not opaque goes on layers over the faces. With Invisible Geometry the
    // art on one solid shows through the art on another, so only that of a lone solid does.
    let layered = solids.iter().all(|(item, ..)| layers::takes_layers(paint_ref(item)));
    if let Some(art) = &mut map_art {
        art.layered = layered && !(art.invisible && solids.len() > 1);
    }
    // The classic surfaces of the solids, with mapped art when the effect has maps. When the art of
    // any solid is past the limits the object's maps share, every solid draws without mapped art.
    let mut classic_arts = if classic {
        let draw = |with_art: bool, copies: &mut usize| {
            let mut budget = MapBudget::default();
            let mut dropped = false;
            let mut arts = Vec::with_capacity(solids.len());
            for (k, (item, member, _, f, _)) in solids.iter().enumerate() {
                let (paint, opacity, blend) = paint_of(item, *member);
                let mapped = map_art.as_ref().filter(|_| with_art).zip(layouts.get(k)).map(|(art, layout)| classic::Mapped {
                    art,
                    layout,
                    budget: &mut budget,
                    copies: &mut *copies,
                });
                let (art, over, left_out) = classic::surface(n, f, &paint, (opacity, blend), &p, mapped);
                dropped |= left_out;
                arts.push((art, over));
            }
            (arts, dropped)
        };
        let mut used = paint_bytes;
        let (arts, left_out) = draw(map_art.is_some(), &mut used);
        *dropped |= left_out;
        if left_out { draw(false, &mut paint_bytes).0 } else { arts }
    } else {
        vec![]
    }
    .into_iter();
    // Which surfaces lie over an underlay of their facets, in one order or whole
    // ([`in_one_order`], [`underlaid_surface`]).
    let seals: Vec<bool> = solids.iter().map(|(.., f, _)| underlaid(f, colored)).collect();
    let seal = |range: std::ops::Range<usize>| seals.get(range).is_some_and(|s| s.iter().any(|s| *s));
    let membrane_graphics = if membrane && graphics_on { mapped_graphics(&p) } else { vec![] };
    let side_graphics = carrier.map(|_| mapped_graphics(&p)).unwrap_or_default();
    // The paint copies of Inflate's graphics and of the side's, apart from those of the surfaces,
    // as on Revolve.
    let mut graphic_copies = 0usize;
    let surfaces: Vec<BuiltSurface> = solids
        .into_iter()
        .map(|(item, member, scopes, f, shape)| {
            let paints = Paints::of(item, closed(shape));
            let depths: Vec<Placed> = f.iter().map(|f| Placed::of(f, shape, paints)).collect();
            let ends = f.iter().map(|f| f.end.filter(|_| !f.away)).collect();
            let (paint, opacity, blend) = paint_of(item, member);
            if classic {
                let (art, over) = classic_arts.next().unwrap_or_else(|| (Node::group(n.id, vec![]), Over::default()));
                return (depths, art, scopes, ends, over);
            }
            // The pieces of Inflate's front and back, and the carrier's pieces of Extrude & Bevel's
            // side, draw the parts of the graphics that fall on them; past the graphics' limits the
            // solid draws without them.
            let art = if !f.iter().any(|f| f.surface.is_some()) {
                Some(SurfaceArt::default())
            } else if !membrane_graphics.is_empty() {
                membrane_art(symbols, n.id, &membrane_graphics, &f, &mut graphic_copies, layered)
            } else if !side_graphics.is_empty() {
                let shade = |f: &Facet, c: vectorcraft_doc::color::Color| Paint::solid(crate::lighting::shade(c, f.illumination));
                graphics::surface_art(symbols, n.id, (&side_graphics, PlanarFace::Side), &f, &shade, &mut graphic_copies, layered)
            } else {
                Some(SurfaceArt::default())
            };
            *dropped |= art.is_none();
            let mut art = art.unwrap_or_default();
            let faces = !art.is_empty() || (split && shared.get(shape).copied().unwrap_or(false));
            let lifted = art.lifts();
            let over = if membrane_graphics.is_empty() && side_graphics.is_empty() {
                Over::default()
            } else {
                art.over(f.iter().map(|f| graphics::outline(f).lit(f.highlight.filter(|_| lifted))).collect())
            };
            (depths, surface_with_parts(n, f, &paint, (opacity, blend), colored, faces, (art.parts, lifted)), scopes, ends, over)
        })
        .collect();
    let sealed = match fx.id.as_str() {
        INFLATE => inflate_options(&p).cap,
        CLASSIC_EXTRUDE => classic_extrude_options(&p).cap,
        _ => extrude_options(&p).cap,
    };
    // One order takes a plain group of faces from each solid, one face for each facet. A lone
    // solid's surface can instead be one clipped composite of all its facets ([`surface`]), which
    // has no faces to order, so it draws whole.
    let plain = |(depths, s, ..): &BuiltSurface| matches!(&s.kind, NodeKind::Group { children, clip: false } if children.len() == depths.len());
    if masks {
        // Each member's surfaces, in the scopes of its opacity mask or blending: its faces in one
        // order when it is opaque and plain, otherwise each surface whole.
        let mut out = vec![];
        let mut surfaces = surfaces.into_iter().zip(members).enumerate().peekable();
        while let Some((first, (s, member))) = surfaces.next() {
            let mut run = vec![s];
            while let Some((_, (s, _))) = surfaces.next_if(|(_, (_, m))| *m == member) {
                run.push(s);
            }
            let flat = run.iter().all(|s| plain(s) && s.1.opacity >= 1.0 && s.1.blend == BlendMode::Normal && s.1.extras().mask.is_none());
            let range = first..first + run.len();
            if ordered(member) && flat {
                let scopes = run.first().map_or(&[][..], |s| s.2);
                let seals = seals.get(range).unwrap_or_default();
                out.push((scopes, Arc::new(Node::group(n.id, in_one_order(n.id, run, first, &arts, sealed, seals)))));
            } else {
                let run = run.into_iter().zip(range).map(|(s, k)| whole_surface(n.id, s, seal(k..k + 1)));
                out.extend(with_graphics(run.collect(), first, &arts));
            }
        }
        return Some((masked(n.id, out), built));
    }
    if !opaque || !surfaces.iter().all(plain) {
        let surfaces = surfaces.into_iter().enumerate().map(|(k, s)| whole_surface(n.id, s, seal(k..k + 1))).collect();
        return Some((with_graphics(surfaces, 0, &arts).into_iter().map(|(_, s)| s).collect(), built));
    }
    Some((vec![Arc::new(Node::group(n.id, in_one_order(n.id, surfaces, 0, &arts, sealed, &seals)))], built))
}

/// A plain `surface` ([`surface`]: a group of its facets) over an underlay of its facets when
/// `seal`, keeping the surface's opacity, blend mode and opacity mask.
fn underlaid_surface(id: NodeId, surface: Node, seal: bool) -> Node {
    let NodeKind::Group { children, clip: false } = &surface.kind else { return surface };
    let Some(mut out) = seal.then(|| crate::lighting::sealed(id, children)).flatten() else { return surface };
    out.opacity = surface.opacity;
    out.blend = surface.blend;
    if let Some(mask) = surface.extras().mask.clone() {
        out.extras_mut().mask = Some(mask);
    }
    out
}

/// The faces of `surfaces` (plain groups of their faces, [`surfaces_for`]'s from index `first`) in
/// one order ([`draw_order`], `sealed` for solids with caps), each of the graphics `arts` of those
/// surfaces right after the last face it is drawn on, of the surfaces that share it. A surface in a gradient with transparent stops
/// carries an opacity mask: its faces go in runs ([`in_runs`]), each carrying the mask, and each of
/// its graphics carries the mask too ([`with_graphics`]), so a graphic is hidden where its cap is.
/// The faces of the surfaces that `seals` marks lie over underlays of themselves
/// ([`underlaid_runs`], [`underlaid_surface`]). With mapped art right after some faces, the faces with
/// art go as late as they can ([`layers::around_art`]), and the layers of mapped art go over all of the
/// faces ([`layers::drawn_over`]).
fn in_one_order(id: NodeId, surfaces: Vec<BuiltSurface<'_>>, first: usize, arts: &[Placement], sealed: bool, seals: &[bool]) -> Vec<Arc<Node>> {
    let masks: Vec<Option<Box<OpacityMask>>> = surfaces.iter().map(|(_, s, ..)| s.extras().mask.clone()).collect();
    let arts: Vec<&Placement> = arts.iter().filter(|(_, at, ..)| (first..first + surfaces.len()).contains(at)).collect();
    let (mut placed, mut faces, mut ends) = (vec![], vec![], vec![]);
    // The place of each face among the faces of its surface, and the mapped art over each surface.
    let (mut listed, mut overs) = (vec![], vec![]);
    for (surface, (depths, s, _, e, over)) in surfaces.into_iter().enumerate() {
        if let NodeKind::Group { children, .. } = s.kind {
            placed.extend(depths);
            listed.extend((0..children.len()).map(|face| (surface, face)));
            faces.extend(children.into_iter().map(|face| Some((surface, face))));
            ends.extend(e.into_iter().map(|end| end.map(|end| (surface, end))));
        }
        overs.push(over);
    }
    // Is a graphic drawn on the end `end` of a surface? It is on the faces of the surfaces that share it
    // ([`placed_graphics`]): those from the first of them to its own.
    let on = |(from, at, face, _): &Placement, end: &Option<(usize, PlanarFace)>| {
        end.is_some_and(|(surface, end)| end == *face && (from.saturating_sub(first)..=at - first).contains(&surface))
    };
    if overs.iter().any(Over::carries_art) {
        for ((surface, face), _) in listed.iter().zip(&ends).filter(|(_, end)| arts.iter().any(|art| on(art, end))) {
            if let Some(over) = overs.get_mut(*surface) {
                over.carry(*face);
            }
        }
    }
    let order = draw_order(&placed, sealed);
    let place = |k: &usize| listed.get(*k).copied().unwrap_or_default();
    let around = layers::around_art(&overs, &order.iter().map(place).collect::<Vec<_>>());
    let order: Vec<usize> = around.into_iter().filter_map(|at| order.get(at).copied()).collect();
    let over = layers::drawn_over(id, &overs, &order.iter().map(place).collect::<Vec<_>>());
    // Each graphic goes right after the last of the faces it is drawn on.
    let last: Vec<Option<usize>> = arts.iter().map(|art| order.iter().rposition(|k| ends.get(*k).is_some_and(|end| on(art, end)))).collect();
    let mut drawn: Vec<(usize, Arc<Node>)> = Vec::with_capacity(order.len() + arts.len());
    for (at, k) in order.into_iter().enumerate() {
        drawn.extend(faces.get_mut(k).and_then(Option::take));
        drawn.extend(last.iter().zip(&arts).filter(|(l, _)| **l == Some(at)).map(|(_, (_, surface, _, art))| {
            let mut art = art.clone();
            if let Some(mask) = masks.get(surface - first).cloned().flatten() {
                Arc::make_mut(&mut art).extras_mut().mask = Some(mask);
            }
            // An index past the surfaces: the graphic goes in a run of its own, with its own mask.
            (masks.len(), art)
        }));
    }
    let takes_underlay = |surface: usize| seals.get(surface) == Some(&true);
    if masks.iter().any(Option::is_some) {
        // The faces of a surface without a mask are sealed run by run before the masked surfaces'
        // faces go in runs of their own, each holding one surface's faces, sealed with its mask.
        let unmasked = underlaid_runs(id, drawn, |s| takes_underlay(s) && masks.get(s).is_some_and(Option::is_none));
        return in_runs(id, unmasked, &masks)
            .into_iter()
            .map(|run| match &run.kind {
                NodeKind::Group { clip: false, .. } if seals.iter().any(|s| *s) && run.extras().mask.is_some() => {
                    Arc::new(underlaid_surface(id, (*run).clone(), true))
                }
                _ => run,
            })
            .chain(over)
            .collect();
    }
    underlaid_runs(id, drawn, takes_underlay).into_iter().map(|(_, face)| face).chain(over).collect()
}

/// `faces` in their drawing order, each with the index of its surface. Each run of consecutive
/// faces of one surface that `seal` takes lies over an underlay of its own faces, clipped to their
/// outline ([`crate::lighting::sealed`]), so no underlay reaches under another surface's faces or a
/// graphic drawn between them. A sealed run keeps its surface's index.
fn underlaid_runs(id: NodeId, faces: Vec<(usize, Arc<Node>)>, seal: impl Fn(usize) -> bool) -> Vec<(usize, Arc<Node>)> {
    let mut out = Vec::with_capacity(faces.len());
    let mut run: Vec<Arc<Node>> = vec![];
    let mut faces = faces.into_iter().peekable();
    while let Some((surface, face)) = faces.next() {
        run.push(face);
        if faces.peek().is_some_and(|(next, _)| *next == surface) {
            continue;
        }
        match seal(surface).then(|| crate::lighting::sealed(id, &run)).flatten() {
            Some(sealed) => {
                out.push((surface, Arc::new(sealed)));
                run.clear();
            }
            None => out.extend(run.drain(..).map(|face| (surface, face))),
        }
    }
    out
}

/// `faces` in their back-to-front order, each with the index of its surface, where some surfaces
/// carry an opacity mask (`masks`, by surface). A face of a surface without one goes in the order
/// on its own. The faces of a masked surface share a run, one group with the surface's mask. Such a
/// face joins its surface's last run unless a face drawn after that run overlaps it: only then does
/// the surface split, where one group can't be both behind and in front of another face.
fn in_runs(id: NodeId, faces: Vec<(usize, Arc<Node>)>, masks: &[Option<Box<OpacityMask>>]) -> Vec<Arc<Node>> {
    use crate::revolve::{Coverage, overlaps};
    struct Run {
        surface: Option<usize>,
        bounds: Rect,
        faces: Vec<Arc<Node>>,
        cover: Vec<Coverage>,
    }
    let mut runs: Vec<Run> = vec![];
    let mut last_run = vec![None; masks.len()];
    // Past this many tests a face starts a run of its own, which never draws out of order.
    let mut budget = crate::revolve::MAX_OVERLAP_TESTS;
    for (surface, face) in faces {
        let Some(cover) = Coverage::of(&face) else {
            // A face with no outline and no box overlaps nothing.
            runs.push(Run { surface: None, bounds: Rect::ZERO, faces: vec![face], cover: vec![] });
            continue;
        };
        if masks.get(surface).is_none_or(Option::is_none) {
            runs.push(Run { surface: None, bounds: cover.bounds, faces: vec![face], cover: vec![cover] });
            continue;
        }
        let mut clear = |r: &Run| {
            budget = budget.saturating_sub(1);
            if !overlaps(r.bounds, cover.bounds) {
                return budget > 0;
            }
            budget = budget.saturating_sub(r.cover.len());
            budget > 0 && r.cover.iter().all(|c| !overlaps(c.bounds, cover.bounds) || !c.meets(&cover))
        };
        let joins = last_run.get(surface).copied().flatten().filter(|&i: &usize| runs.get(i + 1..).is_some_and(|later| later.iter().all(&mut clear)));
        match joins.and_then(|i| runs.get_mut(i)) {
            Some(run) => {
                run.bounds = run.bounds.union(cover.bounds);
                run.faces.push(face);
                run.cover.push(cover);
            }
            None => {
                if let Some(last) = last_run.get_mut(surface) {
                    *last = Some(runs.len());
                }
                runs.push(Run { surface: Some(surface), bounds: cover.bounds, faces: vec![face], cover: vec![cover] });
            }
        }
    }
    runs.into_iter()
        .filter_map(|mut r| {
            let Some(mask) = r.surface.and_then(|s| masks.get(s)).cloned().flatten() else { return r.faces.pop() };
            let mut group = Node::group(id, r.faces);
            group.extras_mut().mask = Some(mask);
            Some(Arc::new(group))
        })
        .collect()
}

/// `n` drawn with its Extrude & Bevel, Inflate or Rotate effect: a group of shaded faces keeping
/// the object's id and transparency, the source path untouched. `None` without such an effect.
/// On a group or layer the effect builds a solid from each path, compound path and type in it,
/// all turned about one shared axis ([`members`]).
pub fn solid_art(n: &Node) -> Option<Node> {
    solid_art_in(None, n)
}

/// [`solid_art`] with the symbols of `doc`: a symbol instance, a live object and a clipping group,
/// alone or in a group, build from the art they show ([`resolve`]).
/// `None` too when that art can't be resolved.
pub fn solid_art_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    solid_art_reporting(doc, n, Build::Vector, &mut None)
}

/// The art [`solid_art_in`] builds, as it is drawn and exported: in Render Settings › Rendered, the
/// image of the lit solids where it can be made ([`rendered`]), in place of the shaded faces that
/// [`solid_art_in`] keeps for bounds, hit testing and snapping.
pub fn solid_art_drawn_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    solid_art_reporting(doc, n, Build::Draw, &mut None)
}

/// [`solid_art_drawn_in`] as the canvas draws it while a 3D and Materials panel control is
/// dragged: a rendered image is made at Low quality, whatever quality the effect holds.
pub fn solid_art_draft_in(doc: Option<&Document>, n: &Node) -> Option<Node> {
    solid_art_reporting(doc, n, Build::Draft, &mut None)
}

/// What a 3D effect's art is built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Build {
    /// The vector art: the shaded faces and the vector shadow, in every mode but wireframe. No
    /// rendered image is made.
    Vector,
    /// Painted measurement art, with rendered images represented by their rectangles and no pixels.
    Bounds,
    /// Only whether the rendered image can be made, with the reason in the warning when it can't:
    /// no art and no pixels.
    Check,
    /// The art drawn and exported: the rendered image where it can be made.
    Draw,
    /// The art drawn while a 3D and Materials panel control is dragged: as [`Build::Draw`], with
    /// the rendered image made at Low quality (one sample a pixel and draft shadow maps).
    Draft,
    /// The art of [`Build::Draw`] for a caller that takes it only with every rendered image made. No
    /// shaded faces stand in for one that can't be made ([`Build::gives_up`]).
    DrawImage,
    /// The art of [`Build::Draft`], under the same condition as [`Build::DrawImage`].
    DraftImage,
}

impl Build {
    /// `settings` as the rendered image is made for this build: Low quality for a draft, the
    /// effect's own settings otherwise.
    pub(crate) fn settings(self, settings: RenderSettings) -> RenderSettings {
        if matches!(self, Build::Draft | Build::DraftImage) { RenderSettings { quality: 0, ..settings } } else { settings }
    }

    /// This build for a caller that drops art without its rendered image.
    pub(crate) fn image_only(self) -> Self {
        match self {
            Build::Draw => Build::DrawImage,
            Build::Draft => Build::DraftImage,
            other => other,
        }
    }

    /// Does the caller drop the art, now that `warning` tells why an image can't be made? The art is
    /// then left incomplete.
    pub(crate) fn gives_up(self, warning: &Option<String>) -> bool {
        matches!(self, Build::DrawImage | Build::DraftImage) && warning.is_some()
    }
}

/// Build the object's 3D art or report its rendered fallback. Object and group effects combine
/// opaque Normal solids with their shadows; item effects keep the plane behind every fill and stroke.
/// Check, Bounds and Draw use the same layer plan.
pub(crate) fn solid_art_reporting(doc: Option<&Document>, n: &Node, build: Build, warning: &mut Option<String>) -> Option<Node> {
    solid_art_with_adjustments(doc, n, build, warning).map(|(art, _)| art)
}

/// [`solid_art_reporting`]'s art and whether the build used a source recolored by the object's own adjustments.
fn solid_art_with_adjustments(doc: Option<&Document>, n: &Node, build: Build, warning: &mut Option<String>) -> Option<(Node, bool)> {
    if !has_solid(n) {
        return None;
    }
    if let Some(art) =
        rendered::draw_recolored(doc, n, false, build, warning, |source, build, warning| solid_art_from_source(doc, source, build, warning))
    {
        return Some((art, true));
    }
    solid_art_from_source(doc, n, build, warning).map(|art| (art, false))
}

/// The solid art built from `n` with its source paints.
fn solid_art_from_source(doc: Option<&Document>, n: &Node, build: Build, warning: &mut Option<String>) -> Option<Node> {
    let object = n;
    let n = &*resolve(doc, n, "").ok()?;
    if is_container(n) {
        return group_solid_art(doc, n, build, warning).map(|art| without_idle_pathfinder(object, art));
    }
    let (path, rule) = profile(n)?;
    let (sources, paints) = solid_paint_sources(n);
    let mut children = vec![];
    let remaining: Vec<Effect>;
    if let Some((index, fx)) = solid(&n.appearance.effects) {
        let shapes = solid_shapes(n, (path, rule), paints, n.appearance.effects.get(..index)?, (&fx.id, &fx.params));
        let (shadow, surfaces) = art_for(doc, n, &n.appearance.effects[index..], &shapes, build, false, warning)?;
        children.extend(shadow.into_iter().chain(surfaces));
        // Later geometry effects act on the projected art as a whole.
        remaining = past_effect(&n.appearance.effects, index, n.id.0);
    } else {
        let own_art = own_shape(n, path, rule, paints)?;
        remaining = without_shown_three_d(crate::without_geometry(&own_art.ran, n.id.0));
        // The object's Transform effects, applied to the shape above, transform the items' raster
        // effects too.
        let mut paints = own_art.shape.items.clone();
        crate::raster::follow_paints(&mut paints, &own_art.ran, n.id.0);
        // Every item's shadow goes behind every item's art.
        let mut shadows = vec![];
        for (source, item) in sources.into_iter().zip(&paints) {
            if let Some((index, _)) = solid(item.effects()) {
                // Its effects as the object's Transform effects have not changed them yet.
                let own = source.unwrap_or(item);
                let shape = own_art.item(item, own, own.effects().get(..index)?)?;
                let (shadow, surfaces) = art_for(doc, n, &item.effects()[index..], &[shape], build, true, warning)?;
                let later: Vec<Effect> = item.effects().iter().skip(index + 1).filter(|e| !is_three_d(&e.id)).cloned().collect();
                let with_later = |mut art: Arc<Node>| {
                    let surface = Arc::make_mut(&mut art);
                    surface.appearance.effects = later.clone();
                    flag_solid_art(surface);
                    art
                };
                // A shadow keeps its own blur (the light's Softness) below the later effects.
                shadows.extend(shadow.into_iter().map(|mut art| {
                    let shadow = Arc::make_mut(&mut art);
                    shadow.appearance.effects.extend(later.iter().cloned());
                    flag_solid_art(shadow);
                    art
                }));
                children.extend(surfaces.into_iter().map(with_later));
            } else {
                let path = &own_art.shape.path;
                let item = crate::geometry::with_part(own_art.flat_item(item), source.unwrap_or(item), path, &GeomContext { doc, ..own_art.ctx });
                let flat = Appearance { items: vec![item], ..Default::default() };
                children.push(Arc::new(crate::group::shape_node(n.id, path.clone(), rule, flat)));
            }
        }
        children.splice(0..0, shadows);
    }
    let mut art = n.clone();
    art.kind = NodeKind::Group { children, clip: false };
    art.appearance = Appearance { effects: remaining, ..Default::default() }.into();
    flag_solid_art(&mut art);
    Some(art)
}

/// Flag `art`, the group of what the 3D effects of an object draw or the group of one surface or shadow in it,
/// when the object has the id 0 ([`vectorcraft_doc::NodeExtras::solid_art`]), for
/// [`crate::reshape::ArtOf::group`]. A surface that is no group stays as it is.
pub(crate) fn flag_solid_art(art: &mut Node) {
    if art.id == NodeId(0) && matches!(art.kind, NodeKind::Group { .. }) {
        art.extras_mut().solid_art = true;
    }
}

/// [`solid_art`] of group or layer `n`: its object-level 3D effect on its members together. The
/// geometry effects before it reshape the members, those after it bend the result as a whole; the
/// group's own fills and strokes are not drawn. `None` when the effect is only on one of the
/// group's own fills or strokes, or when its members can't become solids. Rendered opaque Normal
/// members share one image with their shadows in every build.
fn group_solid_art(doc: Option<&Document>, n: &Node, build: Build, warning: &mut Option<String>) -> Option<Node> {
    let (index, fx) = solid(&n.appearance.effects)?;
    let shapes = solid_members(n, "", n.appearance.effects.get(..index)?, (&fx.id, &fx.params)).ok()?;
    let (shadow, surfaces) = art_for(doc, n, &n.appearance.effects[index..], &shapes, build, false, warning)?;
    let children = shadow.into_iter().chain(surfaces).collect();
    Some(built_group(n, index, children))
}

/// Group or layer `n` with `children`, the art its 3D effect at `index` builds, in place of its
/// members, and the effects past that one, whose Pathfinder effects now combine that art
/// ([`vectorcraft_doc::NodeExtras::object_pieces`]).
pub(crate) fn built_group(n: &Node, index: usize, children: Vec<Arc<Node>>) -> Node {
    let mut art = n.clone();
    // The first piece of the art is drawn, unlike a Shaper group's first member.
    art.extras_mut().shaper = None;
    art.kind = NodeKind::Group { children, clip: false };
    art.appearance = Appearance { effects: past_effect(&n.appearance.effects, index, n.id.0), ..Default::default() }.into();
    if let Some(extras) = art.extras_if_any() {
        extras.object_pieces = false;
        extras.bent_type = None;
        // Combined as the members of a compound shape, the faces would become one area without paint.
        extras.compound_shape = false;
    }
    flag_solid_art(&mut art);
    art
}

/// Where the graphics of the 3D effect of `n` (on the object itself with `item` `None`, else on its
/// fill or stroke `item`) are drawn: the bounds its solids are built with and the maps of their
/// planar faces, or Inflate's puffed faces ([`graphics::GraphicFrame`]). `None` when `n` has no
/// visible Extrude & Bevel, Inflate or Rotate there, or its art can't be built.
pub fn graphic_frame(doc: Option<&Document>, n: &Node, item: Option<usize>) -> Option<graphics::GraphicFrame> {
    frame_of(doc, n, item, &solid)
}

/// [`graphic_frame`] of the 3D effect at `index` in that list, which must be a visible Extrude &
/// Bevel, Rotate, Revolve or Inflate. Inflate's frame places handles on the pieces of its puffed
/// front and back the viewer sees. Revolve's frame is its unrolled side seen from the front, centered on
/// the origin, with no face maps: it sizes a new graphic and places no handles.
pub fn graphic_frame_at(doc: Option<&Document>, n: &Node, item: Option<usize>, index: usize) -> Option<graphics::GraphicFrame> {
    frame_of(doc, n, item, &|fx: &[Effect]| fx.get(index).filter(|e| e.visible && is_three_d(&e.id)).map(|e| (index, e)))
}

/// Does a visible geometry effect come after the 3D effect at `index` in the effects of `n` (on the
/// object itself with `item` `None`, else on its fill or stroke `item`)? Such an effect moves or
/// bends the drawn art, graphics included, while [`graphic_frame_at`] places the graphics on the
/// art before it.
pub fn graphics_reshaped_after(n: &Node, item: Option<usize>, index: usize) -> bool {
    n.appearance.effects_at(item).and_then(|fx| fx.get(index + 1..)).is_some_and(crate::has_geometry)
}

/// Finds a 3D effect in a list of effects, with its index there.
type Pick<'p> = dyn for<'e> Fn(&'e [Effect]) -> Option<(usize, &'e Effect)> + 'p;

/// The size of the side unrolled of the Extrude & Bevel at `index` of the effects of `n` (on the
/// object itself with `item` `None`, else on its fill or stroke `item`), that a new graphic on it
/// fits: on the side of its solid with the longest outline, as wide as the part about x = 0 that
/// does not reach the side's cut, and as tall as the length across its bevels and walls. `None` when that effect is not a visible Extrude & Bevel with a
/// depth, or its art can't be built.
pub fn graphic_side_size(doc: Option<&Document>, n: &Node, item: Option<usize>, index: usize) -> Option<(f64, f64)> {
    let (fx, shapes) = frame_shapes(doc, n, item, &|fx: &[Effect]| fx.get(index).filter(|e| e.visible && e.id == EXTRUDE).map(|e| (index, e)))?;
    side_size(&crate::merged_params(&fx.id, &fx.params), &shapes)
}

/// The 3D effect `pick` finds in the effects of `n` or its `item`, and the shapes it builds from.
fn frame_shapes(doc: Option<&Document>, n: &Node, item: Option<usize>, pick: &Pick<'_>) -> Option<(Effect, Vec<Profile>)> {
    let n = &*source::resolve_at(doc, n, item).ok()?;
    let (fx, shapes) = picked(n, item, pick)?;
    Some((fx.clone(), shapes))
}

/// [`graphic_frame`] of the 3D effect `pick` finds in the effects of `n` or its `item`.
fn frame_of(doc: Option<&Document>, n: &Node, item: Option<usize>, pick: &Pick<'_>) -> Option<graphics::GraphicFrame> {
    let (fx, shapes) = frame_shapes(doc, n, item, pick)?;
    frame_for(&fx, &shapes)
}

/// [`graphic_frame`] of 3D effect `fx` on `shapes` ([`frame_shapes`]).
fn frame_for(fx: &Effect, shapes: &[Profile]) -> Option<graphics::GraphicFrame> {
    if !takes_graphics(&fx.id) {
        return None;
    }
    let p = crate::merged_params(&fx.id, &fx.params);
    let b = union_bounds(shapes)?;
    if fx.id == crate::REVOLVE {
        // Revolve's graphics lie on its unrolled side (in a group, the side of the member with the
        // longest profile): the frame is the part of it seen from the front, with no planar face
        // to place a handle on.
        let options = crate::revolve::revolve_options(&p);
        let (w, h) = shapes
            .iter()
            .filter(|s| crate::revolve::surface_item(&s.items).is_some())
            .filter_map(|s| vectorcraft_three_d::revolve_surface_size(&s.path, b, options))
            .fold((0.0f64, 0.0f64), |best, size| if size.1 > best.1 { size } else { best });
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        return Some(graphics::GraphicFrame::new(Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0), None, None));
    }
    let view = view_options(&p);
    if fx.id == ROTATE {
        let plane = vectorcraft_three_d::plane_face_map(b, view);
        return Some(graphics::GraphicFrame::new(b, plane, None));
    }
    let (parts, bounds) = beveled_parts(&fx.id, &p, shapes, b);
    if fx.id == INFLATE {
        // Inflate's graphics lie on its puffed front and back: the pieces the viewer sees place
        // their handles. A stroke left out places none of its own. When a fill's solid can't be
        // built, or the solids together pass the limit, the art draws its source and no piece
        // places a handle.
        let built: Vec<Facet> = built_solids_cast(INFLATE, &p, &parts, bounds, object_face_limit(), false, true, None)
            .collect::<Result<Vec<_>, String>>()
            .map(|solids| solids.into_iter().flatten().flat_map(|(f, _)| f).collect())
            .unwrap_or_default();
        return Some(graphics::GraphicFrame::inflated(bounds, graphics::MembraneFrame::of(&built)));
    }
    let options = extrude_options(&p);
    let map = |face| vectorcraft_three_d::extrude_face_map(bounds, options, view, face);
    let frame = graphics::GraphicFrame::new(bounds, map(PlanarFace::Front), map(PlanarFace::Back));
    // With graphics on the side, the part of it the viewer sees places their handles.
    let side = side_carrier(&fx.id, &p, &parts, bounds)
        .and_then(|k| parts.get(k))
        .and_then(|(_, _, area, rule, _, _, upright_holes)| side_facets(area, *rule, bounds, &p, *upright_holes).ok())
        .map(|facets| graphics::SideFrame::of(&facets));
    Some(match side {
        Some(side) => frame.with_side(side),
        None => frame,
    })
}

/// The symbols that the visible 3D effects of `n`, and of its fills and strokes that paint, draw on
/// faces the viewer sees. A graphic or a Map Art map on a face turned away, on a face the solid
/// does not have, on art with no paint or on a wireframe draws nothing, so its symbol is left out.
/// A symbol stays in when its effect's shapes can't be worked out.
pub fn shown_graphic_symbols(doc: &Document, n: &Node) -> Vec<String> {
    symbols_on_faces(doc, n, false)
}

/// Does a visible 3D effect of `n`, of its type path or of one of their fills and strokes draw the art
/// of a symbol of `doc` on a face the viewer sees? As in [`shown_graphic_symbols`], but an effect whose
/// shapes can't be worked out, whose shapes have only clear paint, or whose symbol has nothing to draw
/// draws none. On a flat face, art in a hole of the face, past its edges or only on clear paint draws none
/// either. A graphic or map on a curved surface, a wall or a bevel counts wherever its offset puts it.
/// The document crate asks while it places symbol art, and the answer decides how many pieces the
/// placement makes, so it does not depend on what the limits of that placement have left. Each evaluation
/// keeps its own limits. A call made while another one resolves the art of `n` looks only at the names, so
/// a symbol that holds itself ends.
pub fn draws_mapped_symbols(doc: &Document, n: &Node) -> bool {
    thread_local! {
        static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    struct Running;
    impl Drop for Running {
        fn drop(&mut self) {
            RUNNING.set(false);
        }
    }
    let in_doc = |names: Vec<String>| names.iter().any(|name| doc.symbols.iter().any(|s| s.name == *name));
    let on_faces = |n: &Node| {
        if !in_doc(graphic_symbols(n)) {
            return false;
        }
        if RUNNING.replace(true) {
            return true;
        }
        let _running = Running;
        let refusals = vectorcraft_doc::live::generation_refusals();
        let draws = || symbols_on_faces(doc, n, true).iter().any(|name| graphics::draws_art(doc, name));
        vectorcraft_doc::live::without_second_charge(refusals, || crate::measuring_effects(draws))
    };
    let on_path = matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(|a| in_doc(appearance_graphic_symbols(a))));
    if !on_path && !in_doc(graphic_symbols(n)) {
        return false;
    }
    // The effects of type with a painted type path build from that path and the characters together,
    // and the effects of the path from it alone.
    let Some(pieces) = n.separate_type_path() else { return on_faces(n) };
    let together = || {
        let mut art = crate::outline_text_to_paint(n)?;
        art.take_effects_as_group(n);
        Some(on_faces(&art))
    };
    pieces.children().into_iter().flatten().any(|piece| on_faces(piece)) || together().unwrap_or(false)
}

/// [`shown_graphic_symbols`]. With `drawn`, an effect whose shapes can't be worked out gives none, and
/// neither does one whose shapes have only clear paint. Type is then without its painted type path.
fn symbols_on_faces(doc: &Document, n: &Node, drawn: bool) -> Vec<String> {
    let items = n.appearance.items.iter().enumerate().filter(|(_, i)| crate::paints(i) && i.opacity() > 0.0).map(|(k, i)| (Some(k), i.effects()));
    std::iter::once((None, &n.appearance.effects))
        .chain(items)
        .flat_map(|(item, effects)| effects.iter().enumerate().filter(|(_, e)| e.visible).map(move |(index, e)| (item, index, e)))
        .flat_map(|(item, index, e)| {
            let shown = if takes_graphics(&e.id) {
                shown_mapped_graphics(doc, n, (item, index), e, drawn)
            } else if takes_map_art(&e.id) {
                shown_surface_maps(doc, n, (item, index), e, drawn)
            } else {
                vec![]
            };
            if drawn && !shown.is_empty() && !paints_shapes(doc, n, (item, index)) { vec![] } else { shown }
        })
        .collect()
}

/// Do the fills or strokes the effect builds from let its mapped art show?
fn paints_shapes(doc: &Document, n: &Node, (item, index): (Option<usize>, usize)) -> bool {
    let Some((fx, shapes)) = frame_shapes(Some(doc), n, item, &|effects: &[Effect]| effects.get(index).map(|e| (index, e))) else {
        return false;
    };
    let p = crate::merged_params(&fx.id, &fx.params);
    let gradient_masks = gradient_masks_art(&fx.id, &p);
    let surface_shows = |s: &Profile| crate::revolve::surface_item(&s.items).is_some_and(|i| shows_mapped_art(i, s.opacity, gradient_masks));
    match fx.id.as_str() {
        crate::REVOLVE => union_bounds(&shapes)
            .and_then(|b| crate::revolve::graphics_member(&shapes, b, crate::revolve::options_of(&fx.id, &p)))
            .and_then(|k| shapes.get(k))
            .is_some_and(surface_shows),
        crate::CLASSIC_REVOLVE => shapes.iter().any(surface_shows),
        _ => shapes.iter().any(|s| drawn_items(&fx.id, std::slice::from_ref(s)).any(|i| shows_mapped_art(i, s.opacity, gradient_masks))),
    }
}

/// Does the coverage of a gradient mask the art mapped on what it paints, for 3D effect `id` with
/// parameters `p`?
fn gradient_masks_art(id: &str, p: &Value) -> bool {
    match id {
        CLASSIC_EXTRUDE | crate::CLASSIC_REVOLVE => true,
        crate::REVOLVE => crate::revolve::options_of(id, p).shades_material(),
        _ => {
            let view = view_options(p);
            view.has_colored_lights() || view.shades_material()
        }
    }
}

/// Does fill or stroke `i` of a shape with opacity `member` ([`Profile::opacity`]) let the art mapped on
/// what it paints show? A clear one does not, nor one of a clear shape, nor a clear gradient that masks the
/// art ([`gradient_masks_art`]). Pattern tiles paint independently of the art.
fn shows_mapped_art(i: &AppearanceItem, member: f32, gradient_masks: bool) -> bool {
    crate::paints(i) && i.opacity() > 0.0 && member > 0.0 && (!gradient_masks || vectorcraft_doc::coverage::draws_color(i.paint()))
}

/// The symbols of the graphics that 3D effect `fx`, at `index` of the effects of `n` or its `item`,
/// draws ([`symbols_on_faces`]).
fn shown_mapped_graphics(doc: &Document, n: &Node, (item, index): (Option<usize>, usize), fx: &Effect, drawn: bool) -> Vec<String> {
    let mut list = mapped_graphics(&fx.params);
    if list.is_empty() || renders_wireframe(fx) {
        return vec![];
    }
    if let Some((fx, shapes)) = frame_shapes(Some(doc), n, item, &|effects: &[Effect]| effects.get(index).map(|e| (index, e))) {
        // Type with no paint of its own can carry the effect on its painted type path.
        if !shapes.iter().any(|s| s.items.iter().any(crate::paints)) && n.type_path_shape().is_none() {
            return vec![];
        }
        if fx.id == crate::REVOLVE {
            list.retain(|g| g.face == PlanarFace::Front);
        } else if let Some(frame) = frame_for(&fx, &shapes) {
            list.retain(|g| frame.shows(g.face));
            if drawn {
                retain_graphics_on_flat_faces(doc, &fx, &shapes, &frame, &mut list);
            }
        } else if drawn {
            return vec![];
        }
    } else if drawn {
        return vec![];
    }
    list.into_iter().map(|g| g.symbol).collect()
}

/// Keep graphics whose placed bounds reach a flat face outside its holes. At zero volume, each
/// Inflate solid clips its own graphics to its area and applies its own opacity mask. Extrude and
/// Rotate share graphics across runs of solids ([`graphic_runs`]) under the last solid's mask.
fn retain_graphics_on_flat_faces(doc: &Document, fx: &Effect, shapes: &[Profile], frame: &GraphicFrame, list: &mut Vec<MappedGraphic>) {
    let p = crate::merged_params(&fx.id, &fx.params);
    let inflate = fx.id == INFLATE;
    if inflate && inflate_options(&p).volume != 0.0 {
        return;
    }
    // An outward bevel can extend the back cap beyond the outline.
    let extended_back = fx.id == EXTRUDE && extrude_options(&p).bevel.is_some_and(|b| !b.inside);
    let anywhere = |g: &MappedGraphic| g.face == PlanarFace::Side || (extended_back && g.face == PlanarFace::Back);
    if list.iter().all(anywhere) {
        return;
    }
    let gradient_masks = gradient_masks_art(&fx.id, &p);
    let solids = shapes.iter().enumerate().flat_map(|(member, s)| {
        let items = drawn_items(&fx.id, std::slice::from_ref(s)).filter(|i| crate::paints(i));
        items.map(|i| (member, s.opacity, i, region(&s.path, s.rule, i))).collect::<Vec<_>>()
    });
    let mut solids: Vec<_> = solids.collect();
    let fallback;
    let mut steps = 0;
    let areas: Vec<&(PathData, FillRule)> = if solids.iter().any(|(.., (area, _))| area.subpaths.is_empty()) {
        // An empty outline leaves its face unknown. Use the frame bounds and any known Rotate stroke bounds.
        let bounds = if fx.id == ROTATE {
            solids
                .iter()
                .filter(|(_, _, i, _)| matches!(i, AppearanceItem::Stroke(_)))
                .filter_map(|(.., (area, _))| area.bounds())
                .fold(frame.bounds, |bounds, stroke| bounds.union(stroke))
        } else {
            frame.bounds
        };
        fallback = (craft_geom::shapes::rectangle(bounds), FillRule::NonZero);
        vec![&fallback]
    } else {
        // A solid without a face, such as that of the fill of a line, holds no graphics.
        solids.retain(|(.., (area, rule))| {
            let bounds = area.bounds();
            bounds.is_some_and(|b| paths_reach([(area, *rule)], &rect_corners(b), &QUAD, &mut steps))
        });
        if inflate {
            solids.iter().filter(|(_, opacity, i, _)| shows_mapped_art(i, *opacity, gradient_masks)).map(|(.., area)| area).collect()
        } else {
            let runs = graphic_runs(&solids, has_masks(shapes), |(member, opacity, i, _)| GraphicLook {
                member: *member,
                opacity: i.opacity() * opacity,
                blend: i.knockout_blend(),
                masked: masks_surface(i.paint(), gradient_masks),
            });
            let shown = runs.into_iter().filter(|run| run.last().is_some_and(|(_, opacity, i, _)| shows_mapped_art(i, *opacity, gradient_masks)));
            shown.flatten().map(|(.., area)| area).collect()
        }
    };
    list.retain(|g| {
        let mut reaches = || {
            let art = graphics::art_bounds(doc, &g.symbol)?;
            let place = g.placement(art, frame.bounds.center());
            let corners = rect_corners(art).map(|p| place * p);
            let on_face = |(area, rule): &(PathData, FillRule), steps: &mut u64| paths_reach([(area, *rule)], &corners, &QUAD, steps);
            corners.iter().all(|p| p.is_finite()).then(|| areas.iter().any(|area| on_face(area, &mut steps)))
        };
        anywhere(g) || reaches().unwrap_or(true)
    });
}

/// The corners of `r` in order around it.
fn rect_corners(r: Rect) -> [Point; 4] {
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// The triangles of a shape with four corners in order around it.
const QUAD: [[u32; 3]; 2] = [[0, 1, 2], [0, 2, 3]];

/// Does the placed map reach a flat cap on the page, outside its holes?
fn map_overlaps_cap(doc: &Document, m: &SurfaceMap, s: &MapSurface, cap: &CapPlacement) -> Option<bool> {
    let SurfaceKind::End(end) = s.kind else { return None };
    let art = graphics::art_bounds(doc, &m.symbol)?;
    let place = m.placement(art, cap.center, end == PlanarFace::Back);
    let [Some(a), Some(b), Some(c), Some(d)] = rect_corners(art).map(|p| cap.projection.to_page(place * p)) else { return None };
    let corners = [a, b, c, d];
    let faces = cap.faces.iter().map(|face| (face, FillRule::NonZero));
    corners.iter().all(|p| p.is_finite()).then(|| paths_reach(faces, &corners, &QUAD, &mut 0))
}

/// The symbols of the maps that 3D (Classic) effect `fx`, at `index` of the effects of `n` or its
/// `item`, draws ([`symbols_on_faces`]).
fn shown_surface_maps(doc: &Document, n: &Node, (item, index): (Option<usize>, usize), fx: &Effect, drawn: bool) -> Vec<String> {
    let mut maps = surface_maps(&fx.params);
    if maps.is_empty() || classic_shading(&crate::merged_params(&fx.id, &fx.params)).surface == vectorcraft_three_d::ClassicSurface::Wireframe {
        return vec![];
    }
    // An effect on type as a whole can also draw its painted type path, whose surfaces are not
    // numbered here.
    if item.is_some() || n.type_path_shape().is_none() {
        let Some(Ok(surfaces)) = numbered_map_surfaces(Some(doc), n, item, index, drawn) else {
            return if drawn { vec![] } else { maps.into_iter().map(|m| m.symbol).collect() };
        };
        // The viewer sees some of Revolve (Classic)'s whole side from every side.
        maps.retain(|m| {
            m.surface.checked_sub(1).and_then(|k| surfaces.get(k)).is_some_and(|NumberedMapSurface { surface: s, cap, shows_art }| {
                (s.visible || s.kind == SurfaceKind::Side)
                    && (*shows_art || !drawn)
                    && cap.as_ref().and_then(|cap| map_overlaps_cap(doc, m, s, cap)).unwrap_or(true)
            })
        });
    }
    maps.into_iter().map(|m| m.symbol).collect()
}

/// One numbered surface of a 3D object that takes Map Art: what it is, its size laid out flat in
/// points, whether the viewer sees any of it, and the edges of its outline on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSurface {
    pub kind: SurfaceKind,
    pub width: f64,
    pub height: f64,
    pub visible: bool,
    pub outline: Vec<[Point; 2]>,
}

/// The numbered surfaces of the 3D effect at `index` of the effects of `n` (on the object itself
/// with `item` `None`, else on its fill or stroke `item`), which must be an Extrude & Bevel
/// (Classic) or Revolve (Classic), shown or hidden, in the order Map Art numbers them from 1.
/// `None` for any other effect, and when the object's art can't be built.
pub fn map_surfaces_at(doc: Option<&Document>, n: &Node, item: Option<usize>, index: usize) -> Option<Vec<MapSurface>> {
    map_surfaces_at_checked(doc, n, item, index)?.ok()
}

/// Like [`map_surfaces_at`], returning `Some(Err(why))` when shared Revolve sampling or a sweep
/// for the surface list fails, including a sweep of the whole side.
pub fn map_surfaces_at_checked(doc: Option<&Document>, n: &Node, item: Option<usize>, index: usize) -> Option<Result<Vec<MapSurface>, String>> {
    numbered_map_surfaces(doc, n, item, index, false).map(|out| out.map(|surfaces| surfaces.into_iter().map(|s| s.surface).collect()))
}

/// Where a map goes on a flat cap: the center of the cap, its place on the page, and the outline there of
/// each face that the map is clipped to.
struct CapPlacement {
    center: Point,
    projection: FaceMap,
    faces: Vec<PathData>,
}

/// One surface of [`numbered_map_surfaces`].
struct NumberedMapSurface {
    surface: MapSurface,
    /// Where a map goes on it, for a flat cap the viewer sees.
    cap: Option<CapPlacement>,
    /// Do the paint and the opacity of its solid let a map on it show ([`shows_mapped_art`])?
    shows_art: bool,
}

fn numbered_map_surfaces(
    doc: Option<&Document>,
    n: &Node,
    item: Option<usize>,
    index: usize,
    place_caps: bool,
) -> Option<Result<Vec<NumberedMapSurface>, String>> {
    let n = &*source::resolve_at(doc, n, item).ok()?;
    let (fx, shapes) = picked(n, item, &|fx: &[Effect]| fx.get(index).filter(|e| takes_map_art(&e.id)).map(|e| (index, e)))?;
    let p = crate::merged_params(&fx.id, &fx.params);
    let b = union_bounds(&shapes)?;
    // The edges of `facets` on each local surface of `surfaces`, in one pass over the facets: every
    // edge of an end, and the edges of the cells that lie along the sides of the flat surface.
    let seen = |surfaces: &[vectorcraft_three_d::SolidSurface], facets: &[Facet]| -> Vec<Vec<[Point; 2]>> {
        let mut edges: Vec<Vec<[Point; 2]>> = vec![vec![]; surfaces.len()];
        // Each surface laid out flat, and how near a point must be to its side to lie along it.
        let frames: Vec<(Rect, f64)> = surfaces
            .iter()
            .map(|s| {
                let flat = match s.kind {
                    SurfaceKind::Side => Rect::new(-s.width / 2.0, -s.height / 2.0, s.width / 2.0, s.height / 2.0),
                    _ => Rect::new(0.0, 0.0, s.width, s.height),
                };
                (flat, (s.width.max(s.height) * 1e-6).max(1e-9))
            })
            .collect();
        let ends: Vec<(usize, PlanarFace)> = surfaces
            .iter()
            .enumerate()
            .filter_map(|(k, s)| match s.kind {
                SurfaceKind::End(end) => Some((k, end)),
                _ => None,
            })
            .collect();
        for f in facets.iter().filter(|f| !f.away) {
            if let Some(at) = f.end {
                for &(k, end) in &ends {
                    if end == at
                        && let Some(out) = edges.get_mut(k)
                    {
                        for c in &f.contours {
                            out.extend(c.iter().zip(c.iter().cycle().skip(1)).take(c.len()).map(|(a, b)| [*a, *b]));
                        }
                    }
                }
            }
            let Some(cell) = f.cell.as_deref().filter(|c| c.uv.len() == c.page.len()) else { continue };
            let k = cell.surface;
            // A facet of an end adds to an end's surface only its own edges, above.
            if f.end.is_some() && surfaces.get(k).is_some_and(|s| matches!(s.kind, SurfaceKind::End(_))) {
                continue;
            }
            let (Some(&(flat, near)), Some(out)) = (frames.get(k), edges.get_mut(k)) else { continue };
            let count = cell.uv.len();
            for i in 0..count {
                let j = (i + 1) % count;
                let (Some(a), Some(c)) = (cell.uv.get(i), cell.uv.get(j)) else { continue };
                let along = |at: f64, of: fn(&Point) -> f64| (of(a) - at).abs() <= near && (of(c) - at).abs() <= near;
                let on_side = along(flat.x0, |p| p.x) || along(flat.x1, |p| p.x) || along(flat.y0, |p| p.y) || along(flat.y1, |p| p.y);
                if let (true, Some(from), Some(to)) = (on_side, cell.page.get(i), cell.page.get(j)) {
                    out.push([*from, *to]);
                }
            }
        }
        edges
    };
    let cap = |s: &SolidSurface, facets: &[Facet], project: &dyn Fn(PlanarFace) -> Option<FaceMap>| match s.kind {
        SurfaceKind::End(end) if place_caps => {
            let faces = facets.iter().filter(|f| f.end == Some(end)).map(Facet::path).collect();
            Some(CapPlacement { center: s.center?, projection: project(end)?, faces })
        }
        _ => None,
    };
    let listed = |s: &SolidSurface, (visible, outline): (bool, Vec<[Point; 2]>), cap: Option<CapPlacement>, shows_art: bool| {
        let surface = MapSurface { kind: s.kind, width: s.width, height: s.height, visible, outline };
        NumberedMapSurface { surface, cap: cap.filter(|_| visible), shows_art }
    };
    let whole = |outline: Vec<[Point; 2]>| (!outline.is_empty(), outline);
    let gradient_masks = gradient_masks_art(&fx.id, &p);
    let mut out = vec![];
    if fx.id == crate::CLASSIC_REVOLVE {
        let options = match revolve_map_options(&p, &shapes) {
            Ok(options) => options,
            Err(why) => return Some(Err(why)),
        };
        let Some(numbered) = crate::revolve::numbered(&p, &shapes, b, options) else { return Some(Ok(out)) };
        let mut sweep = vectorcraft_three_d::RevolveBudget::default();
        for (s, layout) in shapes.iter().zip(&numbered.layouts).filter(|(s, _)| crate::revolve::surface_item(&s.items).is_some()) {
            let options = vectorcraft_three_d::Revolve { fill_rule: s.rule, ..numbered.options };
            let facets = match sweep.facets(&s.path, b, options) {
                Ok(facets) => facets,
                Err(why) => return Some(Err(why)),
            };
            if layout.surfaces.is_empty() {
                continue;
            }
            let project = |end| layout.ends.as_ref().and_then(|ends| ends.face_map(end));
            let shows_art = crate::revolve::surface_item(&s.items).is_some_and(|i| shows_mapped_art(i, s.opacity, gradient_masks));
            let edges = if numbered.whole.is_some() {
                seen(&layout.surfaces, &facets).into_iter().map(whole).collect()
            } else {
                crate::revolve::seen_edges(layout, &facets)
            };
            out.extend(layout.surfaces.iter().zip(edges).map(|(s, edges)| listed(s, edges, cap(s, &facets, &project), shows_art)));
        }
        return Some(Ok(out));
    }
    let (parts, bounds) = beveled_parts(&fx.id, &p, &shapes, b);
    let options = vectorcraft_three_d::Extrude { map_surfaces: true, ..classic_extrude_options(&p) };
    let view = view_options(&p);
    let project = |end| vectorcraft_three_d::extrude_face_map(bounds, options, view, end);
    // The faces of the solids count together against the limit the art draws within.
    let mut kept = 0usize;
    for (item, opacity, area, rule, _, _, upright_holes) in &parts {
        let options = Extrude { upright_holes: *upright_holes, ..options };
        let surfaces = vectorcraft_three_d::extrude_surfaces(area, *rule, bounds, options).unwrap_or_default();
        let facets = vectorcraft_three_d::extrude(area, *rule, bounds, options, view).unwrap_or_default();
        kept = kept.saturating_add(facets.len());
        if kept > object_face_limit() {
            return None;
        }
        let shows_art = shows_mapped_art(item, *opacity, gradient_masks);
        let edges = seen(&surfaces, &facets).into_iter().map(whole);
        out.extend(surfaces.iter().zip(edges).map(|(s, edges)| listed(s, edges, cap(s, &facets, &project), shows_art)));
    }
    Some(Ok(out))
}

/// [`map_surfaces_at`] for `n` as it is with 3D effect `id` and parameters `p` among the effects of
/// the object itself (`item` `None`) or of its fill or stroke `item`: in place of the effect at
/// `index` when that is an effect `id`, else of the last effect `id` there, or after those effects
/// when there is none. A dialog lists the surfaces of the effect it edits with this, whether or not
/// its preview has changed the object.
pub fn map_surfaces_with(
    doc: Option<&Document>,
    n: &Node,
    (item, index): (Option<usize>, Option<usize>),
    id: &str,
    p: &Value,
) -> Option<Vec<MapSurface>> {
    map_surfaces_with_checked(doc, n, (item, index), id, p)?.ok()
}

/// Like [`map_surfaces_with`], returning Revolve sampling and sweep errors as
/// [`map_surfaces_at_checked`] does, including for the whole side.
pub fn map_surfaces_with_checked(
    doc: Option<&Document>,
    n: &Node,
    (item, index): (Option<usize>, Option<usize>),
    id: &str,
    p: &Value,
) -> Option<Result<Vec<MapSurface>, String>> {
    let (n, index) = with_effect(n, (item, index), id, p)?;
    map_surfaces_at_checked(doc, &n, item, index)
}

/// `n` with the parameters `p` on the effect `id` that [`map_surfaces_with`] describes, and that
/// effect's index.
fn with_effect(n: &Node, (item, index): (Option<usize>, Option<usize>), id: &str, p: &Value) -> Option<(Node, usize)> {
    let mut n = n.clone();
    let effects = n.appearance.effects_mut(item)?;
    let at = index.filter(|&k| effects.get(k).is_some_and(|e| e.id == id)).or_else(|| effects.iter().rposition(|e| e.id == id));
    let index = match at {
        Some(index) => {
            effects.get_mut(index)?.params = p.clone();
            index
        }
        None => {
            effects.push(crate::new_effect(id, p)?);
            effects.len() - 1
        }
    };
    Some((n, index))
}

/// Check sweep limits and choose shared curve sampling before numbering surfaces.
fn revolve_map_options(p: &Value, shapes: &[Profile]) -> Result<vectorcraft_three_d::Revolve, String> {
    let options = crate::revolve::options_of(crate::CLASSIC_REVOLVE, p);
    crate::revolve::shared_options(shapes, options)
}

/// Parameters `p` of the Revolve (Classic) of `n` that [`map_surfaces_with`] finds at `at`, whose map
/// lies around the whole side ([`maps_runs`]), with the side split into one surface for each part of
/// the profile between corner anchors: the map goes to the part the center of its art lies on, with
/// its symbol, scales and rotation, and [`MAP_RUNS`] is set. The art is then cut off at the ends of
/// that part. An error without a map around the whole side, with maps past surface 1, or for a
/// profile that stays one surface.
pub fn split_side_map(doc: Option<&Document>, n: &Node, at: (Option<usize>, Option<usize>), p: &Value) -> Result<Value, String> {
    const NO_ART: &str = "Only the side of a Revolve (Classic) with mapped art can be split";
    let (n, index) = with_effect(n, at, crate::CLASSIC_REVOLVE, p).ok_or(NO_ART)?;
    let n = &*source::resolve_at(doc, &n, at.0)?;
    let found = picked(n, at.0, &|fx: &[Effect]| fx.get(index).filter(|e| e.id == crate::CLASSIC_REVOLVE).map(|e| (index, e)));
    let (_, shapes) = found.ok_or(NO_ART)?;
    let p = crate::merged_params(crate::CLASSIC_REVOLVE, p);
    let b = union_bounds(&shapes).ok_or(NO_ART)?;
    crate::revolve::split_side(&p, &shapes, b, revolve_map_options(&p, &shapes)?)
}

/// The 3D effect `pick` finds in the effects of `n` (resolved) or of its `item`, with the shapes
/// it builds from: the members of a group or layer, or the object's own profile after the geometry
/// effects before the 3D effect.
fn picked<'n>(n: &'n Node, item: Option<usize>, pick: &Pick<'_>) -> Option<(&'n Effect, Vec<Profile>)> {
    Some(if is_container(n) {
        let (index, fx) = pick(&n.appearance.effects).filter(|_| item.is_none())?;
        (fx, solid_members(n, "", n.appearance.effects.get(..index)?, (&fx.id, &fx.params)).ok()?)
    } else {
        let (path, rule) = profile(n)?;
        match item {
            None => {
                let (index, fx) = pick(&n.appearance.effects)?;
                (fx, solid_shapes(n, (path, rule), solid_paints(n), n.appearance.effects.get(..index)?, (&fx.id, &fx.params)))
            }
            Some(k) => {
                let it = n.appearance.items.get(k)?;
                let (index, fx) = pick(it.effects())?;
                let own = own_shape(n, path, rule, vec![it.clone()])?;
                (fx, vec![own.item(own.shape.items.first()?, it, it.effects().get(..index)?)?])
            }
        }
    })
}

/// The bounds of the art symbol `name` of `doc` draws as a graphic, in the symbol's coordinates.
pub fn graphic_bounds(doc: &Document, name: &str) -> Option<Rect> {
    graphics::art_bounds(doc, name)
}

/// `effects`, those of the object `seed` names, without the 3D effect at `index` and the geometry
/// effects before it, which shape the art it projects. Each raster effect before it follows the
/// Transform effects among those ([`crate::without_geometry`]), unless a Transform effect after it
/// makes copies ([`crate::raster::holds_back`]); the effects after it stay as they are. The other visible
/// 3D effects are left out ([`without_shown_three_d`]).
pub(crate) fn past_effect(effects: &[Effect], index: usize, seed: u64) -> Vec<Effect> {
    let (before, after) = effects.split_at(index.min(effects.len()));
    let after = after.get(1..).unwrap_or_default();
    let kept: Vec<Effect> = if after.iter().any(crate::raster::holds_back) {
        before.iter().filter(|e| !is_geometry(&e.id)).cloned().collect()
    } else {
        crate::without_geometry(before, seed)
    };
    without_shown_three_d(kept.into_iter().chain(after.iter().cloned()).collect())
}

/// `effects`, those left on the art that a 3D effect builds, without the visible 3D effects among them:
/// an object draws one of its 3D effects, and another one left there would project that art again.
pub(crate) fn without_shown_three_d(mut effects: Vec<Effect>) -> Vec<Effect> {
    effects.retain(|e| !(e.visible && is_three_d(&e.id)));
    effects
}

/// One solid of a 3D object as a mesh, with the color it is painted.
#[derive(Clone, Debug, PartialEq)]
pub struct SolidMesh {
    pub mesh: Mesh,
    /// The paint's display color (sRGB, 0..1) and its opacity: a gradient's stops averaged, gray
    /// for a pattern.
    pub color: [f32; 4],
    /// The gradient or pattern the mesh is painted with, over the art it is built from; `None` for
    /// a solid color or a library surface. On a side with graphics its points are of the art's plane,
    /// and those of the graphics are of the side unrolled ([`MeshGraphics::unrolled`]).
    pub paint: Option<MeshPaint>,
    /// Is the mesh painted with a gradient or pattern that it shows as its [`Self::color`] because
    /// it has no place on the mesh ([`MeshPaint`])?
    pub averaged: bool,
    /// The graphics mapped onto the mesh when it is the part of a solid's planar face or side that
    /// carries some ([`split_graphics`]); `None` otherwise.
    pub graphics: Option<MeshGraphics>,
    /// The surface's Roughness and Metallic ([`MATERIAL`]); [`vectorcraft_three_d::Material::DEFAULT`]
    /// for the 3D (Classic) effects.
    pub material: vectorcraft_three_d::Material,
    /// The applied library surface, with its texture keys and mapping.
    pub surface: Option<Arc<vectorcraft_doc::SurfaceMaterial>>,
    /// The projection that takes the mesh's points to where the effect draws them on the page;
    /// `None` when it is not known.
    pub projection: Option<vectorcraft_three_d::MeshProjection>,
    /// The blending mode of the fill or stroke the solid is painted with.
    pub blend: BlendMode,
}

impl SolidMesh {
    /// A mesh painted `color` in Normal blending, with no gradient, pattern or graphics, in the
    /// default material, with no projection.
    pub fn plain(mesh: Mesh, color: [f32; 4]) -> Self {
        Self {
            mesh,
            color,
            paint: None,
            averaged: false,
            graphics: None,
            material: vectorcraft_three_d::Material::DEFAULT,
            surface: None,
            projection: None,
            blend: BlendMode::Normal,
        }
    }
}

/// A corner of a mesh's triangle: its position, its normal and its texture coordinates.
pub(crate) type MeshCorner = ([f64; 3], [f64; 3], [f64; 2]);

/// The triangles of `mesh` that `on` gives a point for each corner of, from a triangle's index, its
/// part and its corners, as a mesh of their own with those points in the order of its positions,
/// then the other triangles.
pub(crate) fn take_triangles(mesh: &Mesh, on: impl Fn(usize, MeshPart, &[MeshCorner; 3]) -> Option<[Point; 3]>) -> (Mesh, Vec<Point>, Mesh) {
    let (mut taken, rest) = sort_triangles(mesh, |k, part, corners| Some((0, on(k, part, corners)?)));
    let (taken, points) = taken.remove(&0).unwrap_or_default();
    (taken, points, rest)
}

/// The triangles of `mesh` that `on` gives a surface and a point of it for each corner of, from a
/// triangle's index, its part and its corners, as one mesh for each surface, by its number, with
/// those points in the order of its positions; then the other triangles.
fn sort_triangles(
    mesh: &Mesh,
    on: impl Fn(usize, MeshPart, &[MeshCorner; 3]) -> Option<(usize, [Point; 3])>,
) -> (BTreeMap<usize, (Mesh, Vec<Point>)>, Mesh) {
    let (mut taken, mut rest) = (BTreeMap::<usize, (Mesh, Vec<Point>)>::new(), Mesh::default());
    let corner = |i: u32| {
        let i = i as usize;
        Some((*mesh.positions.get(i)?, *mesh.normals.get(i)?, *mesh.uvs.get(i)?))
    };
    for (k, (&[a, b, c], part)) in mesh.triangles.iter().zip(&mesh.parts).enumerate() {
        let (Some(a), Some(b), Some(c)) = (corner(a), corner(b), corner(c)) else { continue };
        let corners = [a, b, c];
        let into = match on(k, *part, &corners) {
            Some((surface, at)) => {
                let (taken, points) = taken.entry(surface).or_default();
                points.extend(at);
                taken
            }
            None => &mut rest,
        };
        let base = into.positions.len() as u32;
        for (m, n, uv) in corners {
            into.positions.push(m);
            into.normals.push(n);
            into.uvs.push(uv);
        }
        into.triangles.push([base, base + 1, base + 2]);
        into.parts.push(*part);
    }
    (taken, rest)
}

/// The parts of `mesh`, a solid that 3D effect `id` with parameters `p` built about `bounds`, painted
/// `color` from a fill or stroke at `opacity`: the triangles without graphics, then for each planar
/// face that carries graphics (Extrude & Bevel's caps, the plane) the triangles on it as a mesh of
/// their own with the art point of each corner ([`MeshGraphics`]), then those of Extrude & Bevel's
/// side that carry the side's graphics, with the point of the side unrolled each corner shows, by
/// which the canvas places the graphics ([`graphics::surface_art`]). `side` holds those points
/// for each triangle ([`MeshedSolid::mesh_surface`]) of the solid that carries the side's graphics
/// ([`side_carrier`]); it is empty for any other solid. Revolve's meshes are split by their side
/// instead (`revolve::surface_meshes`), so a Revolve's mesh stays plain here.
fn split_graphics(
    id: &str,
    p: &Value,
    bounds: Rect,
    (mesh, side): vectorcraft_three_d::SurfaceMesh,
    (color, opacity): ([f32; 4], f32),
) -> Vec<SolidMesh> {
    let list = graphics::mapped_graphics(p);
    if list.is_empty() || !takes_graphics(id) || id == crate::REVOLVE {
        return vec![SolidMesh::plain(mesh, color)];
    }
    let view = view_options(p);
    let with_graphics = |mesh: Mesh, face: PlanarFace, center: Point, art: Vec<Point>| {
        let unrolled = face == PlanarFace::Side;
        // The canvas draws a cap's graphics over the solid at the fill's or stroke's opacity
        // ([`placed_graphics`]), and the side's within the solid's surface, which takes the opacity
        // as one ([`surface_with_parts`]).
        let (opacity, object) = if unrolled { (1.0, opacity.clamp(0.0, 1.0)) } else { (opacity, 1.0) };
        let graphics = MeshGraphics { face, graphics: list.clone(), map: None, center, unrolled, art, opacity, object, recolor: None };
        SolidMesh { graphics: Some(graphics), ..SolidMesh::plain(mesh, color) }
    };
    let mut rest = mesh;
    let mut on_side = None;
    if !side.is_empty() {
        let (taken, art, left) = take_triangles(&rest, |k, _, _| side.get(k).copied().flatten());
        rest = left;
        on_side = (!taken.is_empty()).then(|| with_graphics(taken, PlanarFace::Side, Point::ZERO, art));
    }
    let mut out = vec![];
    for face in PlanarFace::ALL {
        // A plane has only a front.
        if !list.iter().any(|g| g.face == face) || is_plane(id) && face != PlanarFace::Front {
            continue;
        }
        let on_mesh = if id == ROTATE {
            vectorcraft_three_d::plane_mesh_face(bounds, view)
        } else {
            vectorcraft_three_d::extrude_mesh_face(bounds, extrude_options(p), view, face)
        };
        let Some(on_mesh) = on_mesh else { continue };
        // A bevel of no height lies in its cap's plane, and carries none of the cap's graphics.
        let (taken, art, left) = take_triangles(&rest, |_, part, [a, b, c]| {
            let point = |(m, n, _): &MeshCorner| on_mesh.art_point(*m, *n).filter(|_| matches!(part, MeshPart::Front | MeshPart::Back));
            Some([point(a)?, point(b)?, point(c)?])
        });
        rest = left;
        if !taken.is_empty() {
            out.push(with_graphics(taken, face, bounds.center(), art));
        }
    }
    out.extend(on_side);
    if !rest.is_empty() {
        out.insert(0, SolidMesh::plain(rest, color));
    }
    out
}

/// A solid's mesh with where its triangles lie on its surfaces laid out flat.
enum LaidMesh {
    /// On its side unrolled, for graphics ([`split_graphics`]).
    Side(vectorcraft_three_d::SurfaceMesh),
    /// On its numbered surfaces, for Map Art ([`split_mapped`]), with its place among the object's.
    Numbered(vectorcraft_three_d::NumberedMesh, Box<SolidLayout>),
}

/// The parts of a solid of Extrude & Bevel (Classic) or Revolve (Classic) with Map Art, its mesh and the
/// numbered surface of each triangle ([`MeshedSolid::mesh_numbered`],
/// [`vectorcraft_three_d::revolve_mesh_numbered`]), painted `color`: the triangles without mapped
/// art, then for each surface with a map, in number order, the triangles on it as a mesh of their
/// own with the point of the surface each corner shows, by which the canvas places the art
/// ([`MapArt::parts`]). `layout` is the solid's place among the object's numbered surfaces. With
/// Invisible Geometry only the surfaces with a map are given.
pub(crate) fn split_mapped(
    maps: &MeshMaps,
    layout: &SolidLayout,
    (mesh, numbered): vectorcraft_three_d::NumberedMesh,
    color: [f32; 4],
) -> Vec<SolidMesh> {
    let mut placed: Vec<Option<(MeshMap, SolidSurface)>> =
        layout.surfaces.iter().enumerate().map(|(k, s)| maps.on(layout.first + k).map(|map| (map, *s))).collect();
    let mapped = |k: usize| placed.get(k).is_some_and(Option::is_some);
    let ends: Vec<(usize, vectorcraft_three_d::MeshFace)> = layout
        .surfaces
        .iter()
        .enumerate()
        .filter(|(k, _)| mapped(*k))
        .filter_map(|(k, s)| {
            let (SurfaceKind::End(face), Some(ends)) = (s.kind, &layout.ends) else { return None };
            Some((k, ends.mesh_face(face)?))
        })
        .collect();
    let (taken, rest) = sort_triangles(&mesh, |k, part, [a, b, c]| {
        if let Some((surface, points)) = numbered.get(k).copied().flatten() {
            return mapped(surface).then_some((surface, points));
        }
        // A bevel of no height lies in its end's plane, and carries none of the end's art.
        if !matches!(part, MeshPart::Front | MeshPart::Back | MeshPart::Cut) {
            return None;
        }
        ends.iter().find_map(|(surface, face)| {
            let point = |(m, n, _): &MeshCorner| face.art_point(*m, *n);
            Some((*surface, [point(a)?, point(b)?, point(c)?]))
        })
    });
    let mut out = vec![];
    if !rest.is_empty() && !maps.bare {
        out.push(SolidMesh::plain(rest, color));
    }
    for (k, part) in taken {
        let Some((map, surface)) = placed.get_mut(k).and_then(Option::take) else { continue };
        let on = match surface.kind {
            SurfaceKind::End(face) => (face, surface.center.unwrap_or(Point::ZERO), false),
            _ => (PlanarFace::Side, graphics::map_art::flat_center(&surface), true),
        };
        out.extend(maps.mesh(part, map, on, color));
    }
    out
}

/// Is `paint` a pattern or a gradient with stops, which a mesh shows as a picture where it can
/// ([`MeshPaint`])?
pub(crate) fn is_picture(paint: &Paint) -> bool {
    matches!(paint, Paint::Pattern { .. }) || matches!(paint, Paint::Gradient(g) if !g.gradient.stops.is_empty())
}

/// The color a mesh of `paint` at `opacity` takes ([`SolidMesh::color`]).
pub(crate) fn mesh_color(paint: &Paint, opacity: f32) -> [f32; 4] {
    let (rgb, alpha) = match paint {
        Paint::Solid { color, .. } => (color.to_rgb(), 1.0),
        Paint::Gradient(g) if !g.gradient.stops.is_empty() => {
            let n = g.gradient.stops.len() as f32;
            let mut sum = [0.0f32; 4];
            for s in &g.gradient.stops {
                let [r, gr, b] = s.color.to_rgb();
                sum = [sum[0] + r, sum[1] + gr, sum[2] + b, sum[3] + s.opacity];
            }
            ([sum[0] / n, sum[1] / n, sum[2] / n], sum[3] / n)
        }
        _ => ([0.5; 3], 1.0),
    };
    let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    [unit(rgb[0]), unit(rgb[1]), unit(rgb[2]), unit(alpha * opacity)]
}

/// Add `mesh` to `out`, counting its triangles into `total`, or an error when that passes `limit`.
pub(crate) fn keep_mesh(out: &mut Vec<SolidMesh>, total: &mut usize, mesh: SolidMesh, limit: usize) -> Result<(), String> {
    *total = total.saturating_add(mesh.mesh.triangles.len());
    if *total > limit {
        return Err("The 3D object is too complex to export".into());
    }
    out.push(mesh);
    Ok(())
}

/// The solids effect `fx` builds from `shapes`, as [`art_for`] draws them, as meshes: Rotate turns
/// every fill and stroke; Extrude & Bevel and Inflate build one from each shape's top fill and one
/// from the outline of each stroke. A stroke whose solid is past the limits is left out. Each mesh
/// is counted against `limit` ([`keep_mesh`]) before the next is built. With `rendered`,
/// zero-opacity solids add no meshes or triangles to the budget; the shared bounds stay the same.
/// Without it, a canceled export ([`cancel`]) stops with an error before the next solid.
/// With `source`, each surface of Extrude & Bevel (Classic) that Map Art maps a symbol of its document
/// onto is a mesh of its own ([`split_mapped`]).
fn meshes_for(
    source: Option<&MapSource>,
    fx: &Effect,
    shapes: &[Profile],
    total: &mut usize,
    limit: usize,
    rendered: bool,
) -> Result<Vec<SolidMesh>, String> {
    let label = crate::effect_info(&fx.id).map_or("This effect", |e| e.label.trim_end_matches('…'));
    let b = union_bounds(shapes).ok_or_else(|| format!("{label} requires a shape with at least two anchors"))?;
    let p = crate::merged_params(&fx.id, &fx.params);
    let view = view_options(&p);
    let material = material::of(&fx.id, &p);
    let surface = material::surface(&fx.id, &p).map(Arc::new);
    let extrude = if fx.id == CLASSIC_EXTRUDE { classic_extrude_options(&p) } else { extrude_options(&p) };
    let parts = (!is_plane(&fx.id)).then(|| beveled_parts(&fx.id, &p, shapes, b));
    let maps = MeshMaps::of(source.map(|s| s.doc), &fx.id, &p).filter(|_| fx.id == CLASSIC_EXTRUDE);
    // The numbered surfaces are counted through the parts in order, those of a part whose solid is
    // left out too, as the canvas counts them.
    let mut numbered: Vec<Vec<SolidSurface>> = match &parts {
        Some((parts, bounds)) if maps.is_some() => parts
            .iter()
            .map(|(_, _, area, rule, _, _, upright_holes)| {
                let options = Extrude { upright_holes: *upright_holes, ..extrude };
                vectorcraft_three_d::extrude_surfaces(area, *rule, *bounds, options).unwrap_or_default()
            })
            .collect(),
        _ => vec![],
    };
    let maps = maps.zip(source).and_then(|(maps, source)| {
        let surfaces: Vec<(SurfaceKind, Point)> = numbered.iter().flatten().map(|s| (s.kind, graphics::map_art::flat_center(s))).collect();
        maps.within(source, |surface| surface.checked_sub(1).and_then(|k| surfaces.get(k).copied()))
    });
    // The point of the art each corner of a solid built about `bounds` shows.
    let art_of = |mesh: &Mesh, bounds: Rect| {
        if is_plane(&fx.id) {
            vectorcraft_three_d::plane_mesh_art(mesh, bounds, view)
        } else if fx.id == INFLATE {
            vectorcraft_three_d::inflate_mesh_art(mesh, bounds, inflate_options(&p), view)
        } else {
            vectorcraft_three_d::extrude_mesh_art(mesh, bounds, extrude, view)
        }
    };
    let mut out = vec![];
    // The mesh of `item` on `shape`, built about `bounds`. A solid's parts with and without graphics
    // or mapped art count together against the limit.
    type Built = (LaidMesh, Option<vectorcraft_three_d::MeshProjection>);
    let mut keep = |out: &mut Vec<SolidMesh>, (mesh, projection): Built, (item, shape): (&AppearanceItem, &Profile), bounds: Rect| {
        if !rendered {
            cancel::check().map_err(|e| e.to_string())?;
        }
        let (paint, opacity, blend) = paint_of(item, shape.opacity);
        if rendered && !shadow::casts(opacity) {
            return Ok(());
        }
        let color = mesh_color(&paint, opacity);
        let parts = match (mesh, &maps) {
            (LaidMesh::Numbered(mesh, layout), Some(maps)) => split_mapped(maps, &layout, mesh, color),
            (LaidMesh::Numbered((mesh, _), _), None) => vec![SolidMesh::plain(mesh, color)],
            (LaidMesh::Side(mesh), _) => split_graphics(&fx.id, &p, bounds, mesh, (color, opacity)),
        };
        let traced = if surface.is_none() { MeshPaint::outline_art(item, shape) } else { None };
        let mut area = None;
        parts.into_iter().try_for_each(|mut part| {
            let unrolled = part.graphics.as_ref().is_some_and(|g| g.unrolled);
            // With Invisible Geometry a wall shows its mapped art alone, on no paint.
            let bare = maps.as_ref().is_some_and(|m| m.bare) && unrolled;
            let shown = surface.is_none() && !bare;
            let area = unrolled.then_some(&mut area);
            let at = |mesh: &Mesh| art_of(mesh, bounds);
            let paint = if shown { MeshPaint::of(item, shape, traced.as_ref(), area, opacity, &part.mesh, at) } else { None };
            let averaged = shown && paint.is_none() && is_picture(item.paint());
            // On an end the picture draws the paint itself, with the opacity of its own stops.
            if let Some(g) = part.graphics.as_mut().filter(|g| g.map.is_some() && !g.unrolled && paint.is_some()) {
                g.object = opacity;
            }
            keep_mesh(out, total, SolidMesh { paint, averaged, material, surface: surface.clone(), projection, blend, ..part }, limit)
        })
    };
    if is_plane(&fx.id) {
        for s in shapes {
            for item in &s.items {
                let (area, rule) = region(&s.path, s.rule, item);
                let (mesh, projection) = vectorcraft_three_d::plane_meshed(&area, rule, b, view)?;
                keep(&mut out, (LaidMesh::Side((mesh, vec![])), projection), (item, s), b)?;
            }
        }
        return Ok(out);
    }
    let Some((parts, bounds)) = parts else { return Ok(out) };
    // Inflate lays out every puff at once (they share one eye). Each Inflate and Extrude & Bevel
    // solid is built once, as the loop reaches it: its facets decide whether the art draws it, as
    // [`built_solids`] does, and its faces before projection make its mesh.
    let mut inflated = (fx.id == INFLATE).then(|| {
        let shapes: Vec<(&PathData, FillRule)> = parts.iter().map(|(_, _, area, rule, ..)| (area, *rule)).collect();
        vectorcraft_three_d::inflate_meshed(&shapes, bounds, inflate_options(&p), view)
    });
    // The solid that takes the graphics on Extrude & Bevel's side lays its side out for them.
    let carrier = side_carrier(&fx.id, &p, &parts, bounds);
    let mut kept = 0usize;
    let mut surfaces_before = 0usize;
    for (k, (item, _, area, rule, _, member, upright_holes)) in parts.iter().enumerate() {
        let item: &AppearanceItem = item;
        let layout = maps.as_ref().map(|_| {
            let surfaces = numbered.get_mut(k).map(std::mem::take).unwrap_or_default();
            let first = surfaces_before;
            surfaces_before += surfaces.len();
            Box::new(SolidLayout { first, surfaces, ends: Some(SolidEnds::Extrude(Box::new((bounds, extrude, view)))) })
        });
        let Some(shape) = shapes.get(*member) else { continue };
        #[cfg(test)]
        SOLIDS_BUILT.with(|n| n.set(n.get() + 1));
        let built = match inflated.as_mut() {
            Some(each) => each.next().unwrap_or_else(|| Ok(MeshedSolid::default())),
            None => {
                let options = Extrude { map_surface: carrier == Some(k), upright_holes: *upright_holes, ..extrude };
                vectorcraft_three_d::extrude_meshed(area, *rule, bounds, options, view)
            }
        };
        // A stroke the art leaves out is left out of the meshes too. The faces of the solids kept
        // count together against the object's limit.
        let solid = match built {
            Ok(solid) => solid,
            Err(_) if matches!(item, AppearanceItem::Stroke(_)) => continue,
            Err(e) => return Err(e),
        };
        kept = kept.saturating_add(solid.facets.len());
        if kept > object_face_limit() {
            return Err(vectorcraft_three_d::TOO_COMPLEX_SOLID.to_string());
        }
        let mesh = match layout {
            Some(layout) => solid.mesh_numbered().map(|mesh| LaidMesh::Numbered(mesh, layout)),
            None => solid.mesh_surface().map(LaidMesh::Side),
        };
        match mesh {
            Ok(mesh) => {
                keep(&mut out, (mesh, solid.projection()), (item, shape), bounds)?;
            }
            Err(_) if matches!(item, AppearanceItem::Stroke(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// The solids `n`'s Extrude & Bevel, Inflate, Rotate or Revolve effect builds, as meshes with the
/// colors they are painted ([`SolidMesh`]), faces turned away from the viewer included; meshes
/// with no triangles are left out. On a group or layer, the effect's solids of its members
/// ([`members`]). The object's opacity multiplies every color's. An error when `n` carries no
/// such effect, its solids can't be built, none has a triangle, or together they have more than
/// [`MAX_MESH_TRIANGLES`].
pub fn three_d_meshes(n: &Node) -> Result<Vec<SolidMesh>, String> {
    three_d_meshes_in(None, n)
}

/// [`three_d_meshes`] with the symbols of `doc`: a symbol instance, a live object and a clipping
/// group build from the art they show ([`resolve`]), and each surface that Map Art maps a symbol onto
/// is a mesh of its own ([`MeshGraphics::map`]).
pub fn three_d_meshes_in(doc: Option<&Document>, n: &Node) -> Result<Vec<SolidMesh>, String> {
    meshes_within(doc.map(MapSource::new).as_ref(), n, &mut 0, MAX_MESH_TRIANGLES)
}

/// The meshes of every object in `nodes` ([`three_d_meshes`]), in order, as one 3D asset exports
/// them: the objects share one budget of [`MAX_MESH_TRIANGLES`].
pub fn three_d_meshes_of<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Result<Vec<SolidMesh>, String> {
    three_d_meshes_of_in(None, nodes)
}

/// [`three_d_meshes_of`] with the symbols of `doc` ([`three_d_meshes_in`]).
pub fn three_d_meshes_of_in<'a>(doc: Option<&Document>, nodes: impl IntoIterator<Item = &'a Node>) -> Result<Vec<SolidMesh>, String> {
    meshes_of_within(doc.map(MapSource::new).as_ref(), nodes, MAX_MESH_TRIANGLES)
}

/// [`three_d_meshes_of_in`] with the symbols of `doc`, and whether the meshes leave out art that Map
/// Art maps onto an object because it is past the drawing limits, which every surface of the object
/// counts toward, those turned away from the viewer included.
pub fn three_d_meshes_to_export<'a>(doc: &Document, nodes: impl IntoIterator<Item = &'a Node>) -> Result<(Vec<SolidMesh>, bool), String> {
    let symbols = MapSource::new(doc);
    let meshes = meshes_of_within(Some(&symbols), nodes, MAX_MESH_TRIANGLES)?;
    Ok((meshes, symbols.left_out.get()))
}

/// [`three_d_meshes_of_in`] with the document of `symbols` and a budget of `limit` triangles.
fn meshes_of_within<'a>(symbols: Option<&MapSource>, nodes: impl IntoIterator<Item = &'a Node>, limit: usize) -> Result<Vec<SolidMesh>, String> {
    let mut total = 0usize;
    let mut out = vec![];
    for n in nodes {
        cancel::check().map_err(|e| e.to_string())?;
        out.extend(meshes_within(symbols, n, &mut total, limit)?);
    }
    Ok(out)
}

/// [`three_d_meshes_in`] with the document of `symbols`, with the triangles of every solid added to
/// `total` as it is built and an error as soon as `total` passes `limit`. With Invisible Geometry, an
/// object whose mapped art is all left out has no mesh, and is an error.
fn meshes_within(symbols: Option<&MapSource>, n: &Node, total: &mut usize, limit: usize) -> Result<Vec<SolidMesh>, String> {
    let doc = symbols.map(|s| s.doc);
    // Whether an earlier object left art out: the error below names the reason of this one.
    let earlier = symbols.is_some_and(|s| s.left_out.replace(false));
    if !crate::has_revolve(n) && !has_solid(n) {
        return Err("the object has no 3D effect (Extrude & Bevel, Revolve, Inflate or Rotate)".into());
    }
    let label = built_label(n, builds_revolve(n));
    let n = &*source::resolve_placed(doc, n, label)?;
    // The object's adjustments are in the colors of the meshes, and recolor the art mapped onto them too.
    let recolor = crate::adjust::color_map(&n.appearance.effects).map(Arc::new);
    let meshes = if builds_revolve(n) {
        crate::revolve::revolve_meshes(symbols, n, total, limit)?
    } else if !has_solid(n) {
        return Err("the object has no 3D effect (Extrude & Bevel, Revolve, Inflate or Rotate)".into());
    } else if is_container(n) {
        let (index, fx) = solid(&n.appearance.effects).ok_or("a 3D effect on a group's fill or stroke draws nothing to export")?;
        let label = crate::effect_info(&fx.id).map_or("This effect", |e| e.label.trim_end_matches('…'));
        let shapes = solid_members(n, label, n.appearance.effects.get(..index).unwrap_or_default(), (&fx.id, &fx.params))?;
        meshes_for(symbols, fx, &shapes, total, limit, false)?
    } else {
        let (path, rule) = object_profile(n, label)?;
        let (sources, paints) = solid_paint_sources(n);
        if let Some((index, fx)) = solid(&n.appearance.effects) {
            let before = n.appearance.effects.get(..index).unwrap_or_default();
            let shapes = solid_shapes(n, (path, rule), paints, before, (&fx.id, &fx.params));
            meshes_for(symbols, fx, &shapes, total, limit, false)?
        } else {
            let mut out = vec![];
            if let Some(own) = own_shape(n, path, rule, paints) {
                for (source, item) in sources.into_iter().zip(&own.shape.items) {
                    if let Some((index, fx)) = solid(item.effects())
                        && let Some(shape) = own.item(item, source.unwrap_or(item), item.effects().get(..index).unwrap_or_default())
                    {
                        out.extend(meshes_for(symbols, fx, &[shape], total, limit, false)?);
                    }
                }
            }
            out
        }
    };
    let meshes: Vec<SolidMesh> = meshes
        .into_iter()
        .filter(|m| !m.mesh.is_empty())
        .map(|mut m| {
            m.color[3] *= n.opacity.clamp(0.0, 1.0);
            if let Some(g) = &mut m.graphics {
                g.object *= n.opacity.clamp(0.0, 1.0);
                g.recolor.clone_from(&recolor);
            }
            if let Some(p) = &mut m.paint {
                p.object *= n.opacity.clamp(0.0, 1.0);
            }
            m
        })
        .collect();
    if meshes.is_empty() {
        let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(AppearanceItem::effects));
        let hidden = effects.filter(|e| e.visible).any(|e| MeshMaps::of(doc, &e.id, &crate::merged_params(&e.id, &e.params)).is_some_and(|m| m.bare));
        let why = match (hidden, symbols.is_some_and(|s| s.left_out.get())) {
            (true, true) => "Invisible Geometry hides its faces, and its mapped art is past the drawing limits: simplify the symbols' art",
            (true, false) => "Invisible Geometry hides its faces, and no mapped art draws on them",
            (false, _) => "its 3D effect builds no solid",
        };
        return Err(why.into());
    }
    if let Some(symbols) = symbols.filter(|_| earlier) {
        symbols.left_out.set(true);
    }
    Ok(meshes)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_mesh;

#[cfg(test)]
mod tests_sources;

#[cfg(test)]
mod tests_inline_graphics;

#[cfg(test)]
mod tests_shadow;

#[cfg(test)]
mod tests_revolve_order;

#[cfg(test)]
mod tests_material;
