//! Window › 3D and Materials › Materials › Graphics: art kept as a document symbol (Add as Single
//! Graphic) and mapped onto 3D objects (Extrude & Bevel's caps, a plane, Revolve's side, Inflate's
//! puffed front and back). The
//! graphics an object shows are the `graphics` parameter of its 3D effect, which `effect.setParams`
//! also edits.

use serde_json::{Map, Value, json};
use vectorcraft_doc::{Effect, Node};
use vectorcraft_render::effects;

use super::super::appearance::{edit_targets, index_param, item_target};
use super::super::brushsym::{normalize, selection_art, store_symbol, unreferenced_symbol_name};
use super::super::{CommandSpec, EngineError, NodeId, Result, Session, bad, cmd, has_doc, has_selection, str_param};
use super::{effect_targets, ids_json, with_render_warning};

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "threeD.addGraphic",
            "Add as Single Graphic",
            [],
            None,
            "{name?: string (made unique among the symbols; default Graphic, or the first Graphic N, N from 2, that no symbol has and no 3D effect (a type path's or a graphic style's included), instance or inline graphic in the document, symbols' art included, still names), ids?|id?} keep the selection's art (several objects in their stacking order, whatever the order ids list them in; an id that names no object is an error) as a new document symbol, listed among the 3D and Materials panel's Graphics; the selection stays as it is → {name}",
            has_selection,
            add_graphic
        ),
        cmd!(
            "threeD.mapGraphic",
            "Map Graphic",
            [],
            None,
            "{symbol: name of a document symbol, face?: front|back|side (front; Plane has only a front; the back reads left to right as seen from behind; side is Extrude & Bevel's walls and bevels; on Revolve the front is its swept side, which is the only face; on Inflate the back takes graphics only with Both sides and Cap on), x?: pt, y?: pt (0, 0: the offset of the graphic's center from the center of the object's bounds, in the face's own plane; on Inflate in the art's plane, the graphic carried straight out onto the puffed face; on a side from the middle of the side unrolled flat: on Extrude & Bevel x along the outline, clockwise from its top, and y from the front toward the back; on Revolve x around the axis and y along the profile), scale?: % (1..10000; default 100, or less so the graphic fits inside the object, on Extrude & Bevel's side inside the side unrolled about x = 0, short of its cut, on Revolve inside the half of the side seen from the front), rotation?: degrees (-360..360, 0; counterclockwise), index?: int (the 3D effect's position; default: each object's first 3D effect, its own before its fills' and strokes'), item?: appearance item index|null (refused without index; as effect.setParams), ids?|id?} add a graphic to the 3D effect of each selected object, drawn on that face turned, foreshortened and shaded with it and clipped to it (on a side wrapped around it, and on Inflate following the puff, Twist and Taper carrying the back's, each drawn only where its outside faces the viewer); every object's 3D effect must be Extrude & Bevel (on a solid cap, or on the side, hollow or not), Rotate (the Plane type), Revolve or Inflate; one undo step → {ids, graphic, warning?: why an object in Rendered mode shows its shaded faces, as one with a graphic does}",
            has_doc,
            map_graphic
        ),
        cmd!(
            "threeD.mapArt",
            "Map Art",
            [],
            None,
            "{surface?: integer (1..the object's surface count: Extrude & Bevel (Classic) numbers each solid's front cap and back cap (none on a hollow solid, cap false), then each side wall from corner to corner of the outline, then the bevel above each wall; Revolve (Classic) numbers one surface for each part of the profile between corner anchors, from the first anchor along the path, contour by contour and shape by shape, a part on the axis left out, then with more than 0 and less than 360 degrees and Cap on the two cut faces, unless the cut has no area; past 256 surfaces its whole side is surface 1, and so it is for maps saved before the parts were numbered, in a group the side of the member with the longest profile), symbol?: name of a document symbol|null (with surface: the symbol mapped onto it; null removes the surface's map, also a map kept past the surface count, and is refused with x, y, scaleX, scaleY, rotation or fit true; omitted: the surface's map keeps its symbol, and a surface with no map is refused), x?: pt, y?: pt (-1000000..1000000; the offset of the art's center from the center of the surface laid out flat; a new map starts at 0, 0), scaleX?: %, scaleY?: % (1..10000; of the symbol's own width and height; a new map starts at 100), rotation?: degrees (-360..360; counterclockwise; a new map starts at 0), fit?: bool (false; true is Scale to Fit: the art is centered and scaled to fill the surface, each side on its own when the art is square to the surface, else in proportion; art with no area keeps its scales), clearAll?: bool (false; true removes every map first, so with surface only that surface's map is left), shade?: bool (Shade Artwork: the mapped art takes the tone and highlight of its face), invisible?: bool (Invisible Geometry: with at least one map, only the mapped art is drawn), split?: bool (false; true splits the whole side of a Revolve (Classic) whose map was saved before the parts were numbered into one surface for each part: the map moves to the part the center of its art lies on, where the art is cut off at that part's ends, so the look can change; refused with the other map parameters, without such a map and past 256 surfaces), index?: int (the 3D effect's position; default: each object's first Extrude & Bevel (Classic) or Revolve (Classic), its own before its fills' and strokes'), item?: appearance item index|null (refused without index; as effect.setParams), ids?|id?} set, edit or remove the art mapped onto the numbered surfaces of each selected object's 3D effect, which must be Extrude & Bevel (Classic) or Revolve (Classic) (Rotate (Classic) takes no map); one of surface, clearAll, shade, invisible or split is required; the maps are the effect's mapArt, mapShade, mapInvisible and, on Revolve (Classic), mapRuns parameters; one undo step, and none when nothing changes → {ids: [the objects changed], maps: [the first object's maps]}",
            has_doc,
            map_art
        ),
    ]
}

/// `threeD.addGraphic`: stores the selection's art as a symbol without replacing it with an
/// instance.
fn add_graphic(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "threeD.addGraphic";
    if let Some(key) = p.as_object().and_then(|m| m.keys().find(|k| !["name", "ids", "id"].contains(&k.as_str()))) {
        return Err(bad(C, format!("unknown parameter `{key}`")));
    }
    if p.get("name").is_some_and(|v| v.as_str().is_none_or(|n| n.trim().is_empty())) {
        return Err(bad(C, "`name` must be a name that is not empty"));
    }
    let mut art = selection_art(s, p, C)?.ok_or_else(|| EngineError::Other("nothing selected".into()))?;
    crate::cmd::threads::keep_shown_text(&s.doc()?.doc, &mut art);
    let (art, size, _) = normalize(art)?;
    let d = &s.doc()?.doc;
    let name = match str_param(p, "name").map(str::trim) {
        Some(name) => d.unique_symbol_name(name),
        None => unreferenced_symbol_name(d, "Graphic"),
    };
    s.edit("Add as Single Graphic", |d, _| {
        store_symbol(d, &art, &name, size);
        Ok(())
    })?;
    Ok(json!({ "name": name }))
}

/// The 3D effect of `n` that a graphic goes on when none is named: its own first, then its fills'
/// and strokes', as the 3D and Materials panel finds it.
fn first_three_d(n: &Node) -> Option<(Option<usize>, usize)> {
    let at = |fx: &[Effect]| fx.iter().position(|e| effects::is_three_d(&e.id));
    at(&n.appearance.effects)
        .map(|i| (None, i))
        .or_else(|| n.appearance.items.iter().enumerate().find_map(|(k, item)| at(item.effects()).map(|i| (Some(k), i))))
}

/// `threeD.mapGraphic`: appends a graphic to the 3D effect of each target, after checking that every
/// target takes it.
fn map_graphic(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "threeD.mapGraphic";
    const KEYS: [&str; 10] = ["symbol", "face", "x", "y", "scale", "rotation", "index", "item", "ids", "id"];
    if let Some(key) = p.as_object().and_then(|m| m.keys().find(|k| !KEYS.contains(&k.as_str()))) {
        return Err(bad(C, format!("unknown parameter `{key}`")));
    }
    // An item names where the effect is in that item's list, so it takes an index too.
    if p.get("item").is_some() && p.get("index").is_none() {
        return Err(bad(C, "`item` needs `index`"));
    }
    // The graphic's own settings, checked as the effect checks them.
    let mut given = Map::new();
    for key in ["symbol", "face", "x", "y", "scale", "rotation"] {
        if let Some(v) = p.get(key) {
            given.insert(key.into(), v.clone());
        }
    }
    let base = effects::MappedGraphic::from_value(&Value::Object(given)).map_err(|e| bad(C, e))?;
    let d = &s.doc()?.doc;
    if !d.symbols.iter().any(|sym| sym.name == base.symbol) {
        return Err(bad(C, format!("no symbol named `{}`", base.symbol)));
    }
    let targets: Vec<(NodeId, Option<usize>, usize)> = if p.get("index").is_some() {
        let index = index_param(p, "index", C)?;
        let item = item_target(s, p, C)?;
        effect_targets(s, p, item, Some(index), C)?
    } else {
        let mut out = vec![];
        for id in edit_targets(s, p, C)? {
            let (item, index) = d.node(id).and_then(first_three_d).ok_or_else(|| bad(C, format!("object {} needs a 3D effect", id.0)))?;
            out.push((id, item, index));
        }
        out
    };
    if targets.is_empty() {
        return Err(bad(C, "select an object with a 3D effect"));
    }
    let mut edits = Vec::with_capacity(targets.len());
    let within = effects::three_d_document(d, targets.iter().filter_map(|(id, ..)| d.node(*id)));
    for &(id, item, index) in &targets {
        let n = d.node(id).ok_or(EngineError::NoNode(id))?;
        let Some(effect) = n.appearance.effects_at(item).and_then(|fx| fx.get(index)).filter(|e| effects::is_three_d(&e.id)) else {
            return Err(bad(C, format!("object {} needs a 3D effect at index {index}", id.0)));
        };
        if !effects::takes_graphics(&effect.id) {
            return Err(bad(C, format!("object {}: {}", id.0, effects::GRAPHICS_NOT_TAKEN)));
        }
        // A hollow Extrude & Bevel keeps the graphics it has on its caps, to show when Cap is turned
        // on again, but has no cap to show a new one on. Its side takes graphics.
        let merged = effects::merged_params(&effect.id, &effect.params);
        let extrude = (effect.id == effects::EXTRUDE).then(|| effects::extrude_options(&merged));
        let side = base.face == effects::PlanarFace::Side;
        if !side && extrude.is_some_and(|o| o.depth > 0.0 && !o.cap) {
            return Err(bad(C, format!("object {}: a hollow Extrude & Bevel has no caps: turn on Cap to map a graphic", id.0)));
        }
        // With a depth of 0 the art is a plane, which has only a front.
        if base.face != effects::PlanarFace::Front && extrude.is_some_and(|o| o.depth <= 0.0) {
            return Err(bad(C, format!("object {}: with a depth of 0 the object has one face: map its graphics onto the front", id.0)));
        }
        // Inflate's back takes graphics where it puffs out: with Both sides and Cap on.
        if base.face == effects::PlanarFace::Back && effect.id == effects::INFLATE {
            let o = effects::inflate_options(&merged);
            if !(o.both_sides && o.cap) {
                return Err(bad(C, format!("object {}: Inflate's back takes graphics with Both sides and Cap on", id.0)));
            }
        }
        let mut graphic = base.clone();
        if p.get("scale").is_none()
            && let Some(art) = effects::graphic_bounds(d, &graphic.symbol)
        {
            // A graphic on the side starts fitting inside the side unrolled about x = 0, short of
            // its cut; one on a cap inside the object's bounds.
            let fit = if side {
                effects::graphic_side_size(Some(&within), n, item, index).map(|(w, h)| effects::graphic_fitting_scale(w, h, art))
            } else {
                effects::graphic_frame_at(Some(&within), n, item, index).map(|frame| frame.fitting_scale(art))
            };
            if let Some(fit) = fit {
                graphic.scale = fit;
            }
        }
        let params = effects::with_graphic(&effects::merged_params(&effect.id, &effect.params), &graphic);
        effects::validate_three_d_at_in(Some(&within), n, &effect.id, &params, (item, index)).map_err(|e| bad(C, e))?;
        edits.push((id, item, index, graphic));
    }
    let first = edits.first().map(|(.., g)| g.to_value());
    let ids = s.edit("Map Graphic", |d, _| {
        let mut done = vec![];
        for (id, item, index, graphic) in &edits {
            let Some(e) = d.node_mut(*id).and_then(|n| n.appearance.effects_mut(*item)).and_then(|fx| fx.get_mut(*index)) else { continue };
            let current = effects::upgrade_params(&e.id, &e.params);
            e.params = effects::with_graphic(&current, graphic);
            done.push(*id);
        }
        Ok(done)
    })?;
    with_render_warning(s, &ids, json!({ "ids": ids_json(&ids), "graphic": first }))
}

/// The effect of `n` that Map Art edits when none is named: its first Extrude & Bevel (Classic) or
/// Revolve (Classic), its own before its fills' and strokes'.
fn first_mapped(n: &Node) -> Option<(Option<usize>, usize)> {
    let at = |fx: &[Effect]| fx.iter().position(|e| effects::takes_map_art(&e.id));
    at(&n.appearance.effects)
        .map(|i| (None, i))
        .or_else(|| n.appearance.items.iter().enumerate().find_map(|(k, item)| at(item.effects()).map(|i| (Some(k), i))))
}

/// `threeD.mapArt`: sets, edits or removes the maps of each target's classic 3D effect, after
/// checking that every target takes the change. Nothing is recorded when no target changes.
fn map_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "threeD.mapArt";
    const PLACING: [&str; 6] = ["symbol", "x", "y", "scaleX", "scaleY", "rotation"];
    const KEYS: [&str; 16] = [
        "surface",
        "symbol",
        "x",
        "y",
        "scaleX",
        "scaleY",
        "rotation",
        "fit",
        "clearAll",
        "shade",
        "invisible",
        "split",
        "index",
        "item",
        "ids",
        "id",
    ];
    if let Some(key) = p.as_object().and_then(|m| m.keys().find(|k| !KEYS.contains(&k.as_str()))) {
        return Err(bad(C, format!("unknown parameter `{key}`")));
    }
    let split = super::super::switch_or(p, "split", false, C)?;
    if split && p.as_object().is_some_and(|m| m.keys().any(|key| !matches!(key.as_str(), "split" | "index" | "item" | "ids" | "id"))) {
        return Err(bad(C, "`split` takes only `index`, `item`, `ids` and `id` with it"));
    }
    if p.get("item").is_some() && p.get("index").is_none() {
        return Err(bad(C, "`item` needs `index`"));
    }
    let surface = match p.get("surface") {
        None => None,
        Some(v) => Some(
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| (1..=effects::MAX_MAP_SURFACE).contains(n))
                .ok_or_else(|| bad(C, "`surface` must be a whole number from 1 to the object's surface count"))?,
        ),
    };
    let fit = super::super::switch_or(p, "fit", false, C)?;
    let clear_all = super::super::switch_or(p, "clearAll", false, C)?;
    let flag = |key: &str| -> Result<Option<bool>> {
        match p.get(key) {
            None => Ok(None),
            Some(_) => super::super::switch_or(p, key, false, C).map(Some),
        }
    };
    let (shade, invisible) = (flag("shade")?, flag("invisible")?);
    match surface {
        None if fit || PLACING.iter().any(|k| p.get(*k).is_some()) => {
            return Err(bad(C, "`symbol`, `x`, `y`, `scaleX`, `scaleY`, `rotation` and `fit` need `surface`"));
        }
        None if !clear_all && shade.is_none() && invisible.is_none() && !split => {
            return Err(bad(C, "give `surface`, `clearAll`, `shade`, `invisible` or `split`"));
        }
        _ => {}
    }
    let removes = p.get("symbol").is_some_and(Value::is_null);
    if removes && (fit || PLACING[1..].iter().any(|k| p.get(*k).is_some())) {
        return Err(bad(C, "`symbol: null` removes the map: leave out `x`, `y`, `scaleX`, `scaleY`, `rotation` and `fit`"));
    }
    let d = &s.doc()?.doc;
    let targets: Vec<(NodeId, Option<usize>, usize)> = if p.get("index").is_some() {
        let index = index_param(p, "index", C)?;
        let item = item_target(s, p, C)?;
        effect_targets(s, p, item, Some(index), C)?
    } else {
        let mut out = vec![];
        for id in edit_targets(s, p, C)? {
            let found = d.node(id).and_then(first_mapped);
            let (item, index) = found.ok_or_else(|| bad(C, format!("object {}: {}", id.0, effects::MAP_ART_NOT_TAKEN)))?;
            out.push((id, item, index));
        }
        out
    };
    if targets.is_empty() {
        return Err(bad(C, "select an object with a 3D effect"));
    }
    let mut edits = Vec::with_capacity(targets.len());
    let within = effects::three_d_document(d, targets.iter().filter_map(|(id, ..)| d.node(*id)));
    for &(id, item, index) in &targets {
        let n = d.node(id).ok_or(EngineError::NoNode(id))?;
        let Some(effect) = n.appearance.effects_at(item).and_then(|fx| fx.get(index)).filter(|e| effects::is_three_d(&e.id)) else {
            return Err(bad(C, format!("object {} needs a 3D effect at index {index}", id.0)));
        };
        if !effects::takes_map_art(&effect.id) {
            return Err(bad(C, format!("object {}: {}", id.0, effects::MAP_ART_NOT_TAKEN)));
        }
        let merged = effects::merged_params(&effect.id, &effect.params);
        let mut params = merged.clone();
        if clear_all {
            params[effects::MAP_ART] = json!([]);
        }
        if split {
            if effect.id != effects::CLASSIC_REVOLVE {
                return Err(bad(C, format!("object {}: `split` needs a Revolve (Classic) at index {index}", id.0)));
            }
            params = effects::split_side_map(Some(&within), n, (item, Some(index)), &merged).map_err(|e| bad(C, format!("object {}: {e}", id.0)))?;
        }
        if let Some(surface) = surface {
            // Read before clearAll empties the list, so with clearAll the surface keeps its map.
            let current = effects::surface_maps(&merged).into_iter().find(|m| m.surface == surface);
            let removes_stored = removes && current.is_some();
            let surfaces = if removes_stored {
                vec![]
            } else {
                // Art that can't be built has no surfaces: the effect's own check says why.
                match effects::map_surfaces_at_checked(Some(&within), n, item, index) {
                    Some(surfaces) => surfaces.map_err(|e| bad(C, e))?,
                    None => {
                        effects::validate_three_d_at_in(Some(&within), n, &effect.id, &merged, (item, index)).map_err(|e| bad(C, e))?;
                        vec![]
                    }
                }
            };
            let flat = surfaces.get(surface - 1);
            if flat.is_none() && !removes_stored {
                return Err(bad(C, format!("object {}: `surface` must be from 1 to {}, the object's surface count", id.0, surfaces.len())));
            }
            if removes {
                params = effects::with_surface_map(&params, surface, None);
            } else if let Some(flat) = flat {
                // The values given go over the surface's map, or over a new map's defaults.
                let mut given = match (&current, p.get("symbol")) {
                    (Some(m), _) => m.to_value(),
                    (None, Some(_)) => json!({ "surface": surface }),
                    (None, None) => return Err(bad(C, format!("object {}: surface {surface} has no map: give `symbol`", id.0))),
                };
                for key in PLACING {
                    if let Some(v) = p.get(key) {
                        given[key] = v.clone();
                    }
                }
                let mut map = effects::SurfaceMap::from_value(&given).map_err(|e| bad(C, e))?;
                // A map whose symbol was deleted keeps it while the request leaves `symbol` out; a
                // symbol the request names must exist.
                if !d.symbols.iter().any(|sym| sym.name == map.symbol) && (p.get("symbol").is_some() || current.is_none()) {
                    return Err(bad(C, format!("no symbol named `{}`", map.symbol)));
                }
                if fit {
                    // Art or a surface with no area has no size to fit: the map is centered and
                    // keeps its scales.
                    let scales = effects::graphic_bounds(d, &map.symbol).and_then(|art| map.fitting_scales(art, (flat.width, flat.height)));
                    let (scale_x, scale_y) = scales.unwrap_or((map.scale_x, map.scale_y));
                    map = effects::SurfaceMap { x: 0.0, y: 0.0, scale_x, scale_y, ..map };
                }
                let first = effects::surface_maps(&params).is_empty();
                params = effects::with_surface_map(&params, surface, Some(&map));
                // `surface` counts the surfaces the effect lists now, also when clearAll left the map
                // to be the first one again. A first map on a side with too many parts is around the
                // whole side, and stays there when the profile gets fewer.
                if let Some(runs) = params.get_mut(effects::MAP_RUNS) {
                    *runs = json!(effects::maps_runs(&merged) && !(first && flat.kind == effects::SurfaceKind::Side));
                }
            }
        }
        for (key, value) in [(effects::MAP_SHADE, shade), (effects::MAP_INVISIBLE, invisible)] {
            if let Some(on) = value {
                params[key] = json!(on);
            }
        }
        let state = |p: &Value| {
            let on = |key: &str| effects::flag(p, key, false);
            (effects::surface_maps(p), effects::maps_runs(p), [on(effects::MAP_SHADE), on(effects::MAP_INVISIBLE)])
        };
        let (before, after) = (state(&merged), state(&params));
        let removes_only = (removes && !clear_all) || (clear_all && surface.is_none());
        let pure_removal = removes_only && after.0.len() < before.0.len() && after.2 == before.2;
        let validate = |params: &Value| effects::validate_three_d_at_in(Some(&within), n, &effect.id, params, (item, index));
        // A stored map can be removed even if the effect already fails validation.
        if !pure_removal || validate(&merged).is_ok() {
            validate(&params).map_err(|e| bad(C, e))?;
        }
        let maps: Vec<Value> = after.0.iter().map(effects::SurfaceMap::to_value).collect();
        let changed = after != before;
        edits.push((id, item, index, params, changed, maps));
    }
    let first = edits.first().map(|(.., maps)| maps.clone()).unwrap_or_default();
    if !edits.iter().any(|(.., changed, _)| *changed) {
        return Ok(json!({ "ids": [], "maps": first }));
    }
    let ids = s.edit("Map Art", |d, _| {
        let mut done = vec![];
        for (id, item, index, params, changed, _) in &edits {
            let Some(e) = d.node_mut(*id).and_then(|n| n.appearance.effects_mut(*item)).and_then(|fx| fx.get_mut(*index)).filter(|_| *changed) else {
                continue;
            };
            let mut current = effects::upgrade_params(&e.id, &e.params);
            for key in [effects::MAP_ART, effects::MAP_RUNS, effects::MAP_SHADE, effects::MAP_INVISIBLE] {
                if let (Some(v), Some(m)) = (params.get(key), current.as_object_mut()) {
                    m.insert(key.into(), v.clone());
                }
            }
            e.params = current;
            done.push(*id);
        }
        Ok(done)
    })?;
    Ok(json!({ "ids": ids_json(&ids), "maps": first }))
}

#[cfg(test)]
#[path = "graphics_tests.rs"]
mod tests;
