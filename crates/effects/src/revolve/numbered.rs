//! The numbered surfaces Map Art places symbols on for Revolve (Classic), counted through every shape
//! one effect sweeps. The canvas, the exports, the checks and the list of surfaces all number them
//! here, so one number names one surface everywhere.
use std::collections::HashMap;

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_three_d::{Facet, Revolve, SolidSurface, SurfaceKind};

use super::{graphics_member, surface_item};
use crate::solids::Profile;
use crate::solids::graphics::map_art::{
    MAP_ART, MAP_RUNS, MAX_RUN_SURFACES, SIDE_STAYS_WHOLE, SolidEnds, SolidLayout, SurfaceMap, maps_runs, surface_maps,
};

/// The numbered surfaces of the shapes one Revolve (Classic) sweeps.
pub(crate) struct Numbered {
    /// Each shape's place among them. A shape with no fill or stroke has none.
    pub(crate) layouts: Vec<SolidLayout>,
    /// The options every shape is swept with so that its faces lie on them.
    pub(crate) options: Revolve,
    /// The shape whose whole side is the only surface, instead of one for each part of a profile.
    pub(crate) whole: Option<usize>,
}

impl Numbered {
    /// Surface `number`, counted from 1; `None` past the last.
    pub(crate) fn surface(&self, number: usize) -> Option<&SolidSurface> {
        let index = number.checked_sub(1)?;
        self.layouts.iter().find_map(|l| l.surfaces.get(index.checked_sub(l.first)?))
    }
}

/// The numbered surfaces of `shapes`, swept about the axis of `b` with `options`, for Revolve (Classic)
/// parameters `p`: shape by shape, those of [`vectorcraft_three_d::revolve_surfaces`]. The whole side
/// of the shape with the longest profile is the only one for maps placed around it ([`maps_runs`]) and
/// past [`MAX_RUN_SURFACES`]. They are counted before a face is built. `None` when nothing is swept.
pub(crate) fn numbered(p: &Value, shapes: &[Profile], b: Rect, options: Revolve) -> Option<Numbered> {
    if maps_runs(p)
        && let Some(layouts) = run_layouts(shapes, b, options)
    {
        let options = Revolve { map_surface: false, map_runs: true, ..options };
        return layouts.iter().any(|l| !l.surfaces.is_empty()).then_some(Numbered { layouts, options, whole: None });
    }
    let options = Revolve { map_surface: true, map_runs: false, ..options };
    let longest = graphics_member(shapes, b, options)?;
    let (width, height) = vectorcraft_three_d::revolve_surface_size(&shapes.get(longest)?.path, b, options)?;
    let side = SolidSurface { kind: SurfaceKind::Side, width, height, center: None };
    let layout = |k: usize| {
        if k == longest { SolidLayout { first: 0, surfaces: vec![side], ends: None } } else { SolidLayout { first: 1, surfaces: vec![], ends: None } }
    };
    Some(Numbered { layouts: (0..shapes.len()).map(layout).collect(), options, whole: Some(longest) })
}

/// Each of `shapes`' surfaces, one for each part of its profile; `None` past [`MAX_RUN_SURFACES`].
fn run_layouts(shapes: &[Profile], b: Rect, options: Revolve) -> Option<Vec<SolidLayout>> {
    let options = Revolve { map_surface: false, map_runs: true, ..options };
    let mut first = 0;
    let mut out = Vec::with_capacity(shapes.len());
    for s in shapes {
        let options = Revolve { fill_rule: s.rule, ..options };
        let surfaces = if surface_item(&s.items).is_some() { vectorcraft_three_d::revolve_surfaces(&s.path, b, options) } else { vec![] };
        let next = first + surfaces.len();
        if next > MAX_RUN_SURFACES {
            return None;
        }
        out.push(SolidLayout { first, surfaces, ends: Some(SolidEnds::Revolve(Box::new((b, options)))) });
        first = next;
    }
    Some(out)
}

/// What the viewer sees of each surface of `layout`, one shape's place among surfaces that follow the
/// parts of its profile, from `facets`, its faces: whether any of it, and the edges on the page round
/// the part seen. An edge between two faces the viewer sees is not one of them.
pub(crate) fn seen_edges(layout: &SolidLayout, facets: &[Facet]) -> Vec<(bool, Vec<[Point; 2]>)> {
    let mut out: Vec<(bool, Vec<[Point; 2]>)> = vec![(false, vec![]); layout.surfaces.len()];
    for (surface, (visible, edges)) in layout.surfaces.iter().zip(out.iter_mut()) {
        let SurfaceKind::End(end) = surface.kind else { continue };
        if layout.ends.as_ref().and_then(|ends| ends.face_map(end)).is_none() {
            continue;
        }
        // The path of a cut face has straight edges and holds its holes, which its contours leave out.
        for c in facets.iter().filter(|f| f.end == Some(end)).flat_map(|f| f.path().subpaths) {
            *visible = true;
            let points = c.anchors.iter().map(|a| a.p);
            edges.extend(points.clone().zip(points.cycle().skip(1)).take(c.anchors.len()).map(|(a, b)| [a, b]));
        }
    }
    // Faces that meet have the same corners on the flat surface, bit for bit.
    let key = |p: Point| ((p.x + 0.0).to_bits(), (p.y + 0.0).to_bits());
    let mut sides = vec![];
    let mut shared: HashMap<_, usize> = HashMap::new();
    for cell in facets.iter().filter(|f| f.end.is_none()).filter_map(|f| f.cell.as_deref()) {
        let corners: Vec<(Point, Point)> = cell.uv.iter().copied().zip(cell.page.iter().copied()).collect();
        for (&(u, a), &(v, b)) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            let (u, v) = (key(u), key(v));
            let side = (cell.surface, u.min(v), u.max(v));
            *shared.entry(side).or_default() += 1;
            sides.push((side, [a, b]));
        }
    }
    for (side, ends) in sides {
        let Some((visible, edges)) = out.get_mut(side.0) else { continue };
        *visible = true;
        if side.1 != side.2 && shared.get(&side) == Some(&1) {
            edges.push(ends);
        }
    }
    out
}

/// Revolve (Classic) parameters `p`, whose map lies around the whole side of `shapes`, with that map on
/// the surface of the part of the profile that the center of its art lies on, at the same place there.
/// The map keeps its symbol, scales and rotation. A split requires a map on surface 1 and refuses
/// maps on higher surfaces.
pub(crate) fn split_side(p: &Value, shapes: &[Profile], b: Rect, options: Revolve) -> Result<Value, String> {
    const NO_SIDE: &str = "The object has no revolved side to split";
    if maps_runs(p) {
        return Err("The art is not mapped around the whole side".into());
    }
    let map = surface_maps(p).into_iter().find(|m| m.surface == 1).ok_or("The whole side has no mapped art")?;
    if let Some(maps) = p.get(MAP_ART).and_then(Value::as_array)
        && maps.iter().any(|m| m.get("surface").and_then(Value::as_u64).is_some_and(|surface| surface > 1))
    {
        return Err("Remove the maps past surface 1 before splitting the side".into());
    }
    let mut out = p.clone();
    out[MAP_ART] = json!([]);
    let runs = numbered(&out, shapes, b, options).ok_or(NO_SIDE)?;
    if runs.whole.is_some() {
        return Err(SIDE_STAYS_WHOLE.into());
    }
    let whole = numbered(p, shapes, b, options).and_then(|side| side.whole).ok_or(NO_SIDE)?;
    let (shape, layout) = shapes.get(whole).zip(runs.layouts.get(whole)).ok_or(NO_SIDE)?;
    let options = Revolve { fill_rule: shape.rule, ..options };
    let (run, at) = vectorcraft_three_d::revolve_split(&shape.path, b, options, Point::new(map.x, map.y)).ok_or(NO_SIDE)?;
    let moved = SurfaceMap { surface: layout.first + run + 1, x: at.x, y: at.y, ..map }.to_value();
    SurfaceMap::from_value(&moved)?;
    out[MAP_ART] = json!([moved]);
    out[MAP_RUNS] = json!(true);
    Ok(out)
}
