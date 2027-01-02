use super::{
    AppearanceItem, Arc, BTreeSet, Bristle, Brush, BrushKind, Color, Document, EngineError, Node, NodeId, NodeKind, Paint, Result, Session, Value,
    anchor, appearance_owner, bad, brush, check_numbers, find_command, given, given_objects, ids_json, json, name_param, names_param, ok,
    owns_members_appearance, roots, selection_art, set_unknown, str_param, switch_or,
};
use crate::cmd::newart::NewArt;
use crate::cmd::params::check_option_keys;
use crate::cmd::textwrap_results::{fit_made_wraps, note_dropped, pieces_keep, set_wrap_alone, warn_dropped, with_dropped};
use crate::cmd::{is_reading_saved_step, stored_color_value, trimmed_param};
use vectorcraft_doc::ClippingPathAt;
use vectorcraft_doc::text::{same_attr, wrap_outline_units};

// ---------- brushes ----------

/// The objects under `ids` that take a brush (paths, compound paths and compound shapes), in walk order, each
/// listed once where it is first reached. An object in a compound path or compound shape, at any depth, stands
/// for that compound ([`appearance_owner`]), as in the paint and stroke commands.
pub fn brush_targets(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    fn collect(n: &Node, seen: &mut std::collections::HashSet<NodeId>, out: &mut Vec<NodeId>) {
        if owns_members_appearance(n) || matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. }) {
            if seen.insert(n.id) {
                out.push(n.id);
            }
            return;
        }
        for c in n.children().into_iter().flatten() {
            collect(c, seen, out);
        }
    }
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        collect(appearance_owner(d, n), &mut seen, &mut out);
    }
    out
}

/// The brush of the top stroke that object `id` of `d` draws with: for an object in a compound path or compound
/// shape, the compound's ([`appearance_owner`]). This is the stroke `brush.apply` changes.
pub fn drawn_brush(d: &Document, id: NodeId) -> Option<&str> {
    appearance_owner(d, d.node(id)?).appearance.stroke()?.brush.as_deref()
}

pub(super) fn brush_list(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let list: Vec<Value> = brush::library(d).iter().map(|b| json!({"name": b.name, "type": b.kind.type_id()})).collect();
    Ok(json!({ "brushes": list, "current": brush::current(d) }))
}

pub(super) fn brush_get(s: &mut Session, p: &Value) -> Result<Value> {
    let name = name_param(p, "brush.get")?;
    let b = brush::find(&s.doc()?.doc, name).ok_or_else(|| EngineError::Other(format!("no brush named `{name}`")))?;
    let mut v = serde_json::to_value(&b).unwrap_or_default();
    // A scatter brush saves its hue, saturation and brightness jitter only when they are not 0;
    // brush.get shows them either way.
    if let (BrushKind::Scatter(sc), Some(o)) = (&b.kind, v.as_object_mut()) {
        o.entry("hue_jitter").or_insert(json!(sc.hue_jitter));
        o.entry("saturation_jitter").or_insert(json!(sc.saturation_jitter));
        o.entry("brightness_jitter").or_insert(json!(sc.brightness_jitter));
    }
    Ok(v)
}

/// The art `brush.new` takes from `ids` or `id`, else from the selection ([`selection_art`]), with
/// each clipping path first, as a brush keeps its art ([`brush::store`]).
pub(super) fn brush_selection_art(s: &mut Session, p: &Value) -> Result<Value> {
    let art = selection_art(s, p, "brush.selectionArt")?;
    Ok(json!({ "art": art.map(brush::art_json) }))
}

/// The stroke a brush gives paths without one: the current stroke, with the shape its swatch gives
/// it, else black.
pub(crate) fn brush_stroke(s: &Session) -> NewArt {
    let paint = if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() };
    NewArt::plain_stroke(&s.paint, paint, 1.0)
}

/// Paint paths `ids` of `d` with brush `name` (a path without a stroke takes the one of `stroke`,
/// fitted to its own box).
pub(crate) fn apply_brush(d: &mut Document, ids: &[NodeId], name: &str, stroke: &NewArt) {
    for id in ids {
        let Some(n) = d.node_mut(*id) else { continue };
        let unpainted = n.appearance.stroke().is_none_or(|st| st.paint.is_none());
        if unpainted {
            n.appearance.set_stroke(stroke.appearance.stroke_paint());
        }
        if let Some(st) = n.appearance.stroke_mut() {
            if st.width <= 0.0 {
                st.width = 1.0;
            }
            st.brush = Some(name.to_string());
            // The path's own brush settings (Options of Selected Object) go with the brush they set.
            st.clear_brush_options();
        }
        if unpainted {
            stroke.fit_stroke(n);
        }
    }
}

pub(super) fn brush_apply(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.apply";
    let name = name_param(p, C)?.to_string();
    if brush::find(&s.doc()?.doc, &name).is_none() {
        return Err(bad(C, format!("no brush named `{name}`")));
    }
    let ids = brush_targets(&s.doc()?.doc, &roots(s, p)?);
    let stroke = brush_stroke(s);
    crate::cmd::colorcmds::edit_if_changed(s, "Apply Brush", |before, d| {
        d.unknown.insert(brush::CURRENT_KEY.into(), json!(name));
        apply_brush(d, &ids, &name, &stroke);
        let changed = brush::current(before).as_deref() != Some(name.as_str()) || ids.iter().any(|id| before.node(*id) != d.node(*id));
        Ok(((), changed))
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

pub(super) fn brush_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = brush_targets(&s.doc()?.doc, &roots(s, p)?);
    crate::cmd::colorcmds::edit_if_changed(s, "Remove Brush Stroke", |before, d| {
        let current = brush::current(before);
        let (mut removed, mut removed_current) = (false, false);
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                for it in &mut n.appearance.items {
                    // A stroke without a brush keeps how its width profile applies to a brush.
                    if let AppearanceItem::Stroke(st) = it
                        && st.brush.is_some()
                    {
                        removed = true;
                        removed_current |= st.brush == current;
                        st.brush = None;
                        st.clear_brush_options();
                    }
                }
            }
        }
        // Applying a brush also made it current, and nothing else in the UI clears it, so without
        // this every later Paintbrush stroke keeps the brush the user just removed (#8552).
        if removed_current {
            d.unknown.remove(brush::CURRENT_KEY);
        }
        Ok(((), removed))
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

pub(super) fn brush_set_current(s: &mut Session, p: &Value) -> Result<Value> {
    match p.get("name").filter(|v| !v.is_null()) {
        Some(v) => {
            let n = v.as_str().ok_or_else(|| bad("brush.setCurrent", "`name` must be a string"))?;
            if brush::find(&s.doc()?.doc, n).is_none() {
                return Err(bad("brush.setCurrent", format!("no brush named `{n}`")));
            }
            set_unknown(s, brush::CURRENT_KEY, Some(json!(n)))?;
        }
        None => set_unknown(s, brush::CURRENT_KEY, None)?,
    }
    ok()
}

/// The definition fields that `params` change field by field when the brush has them as objects:
/// `{colorization: {method: "hueShift"}}` keeps the key color, and an art brush's `scale` with only
/// `start` keeps `end`.
const MERGED_FIELDS: [&str; 2] = ["colorization", "scale"];

fn merge(base: &mut Value, patch: &Value) {
    if let (Some(b), Some(pt)) = (base.as_object_mut(), patch.as_object()) {
        for (k, v) in pt {
            match (b.get_mut(k).and_then(Value::as_object_mut), v.as_object()) {
                (Some(inner), Some(fields)) if MERGED_FIELDS.contains(&k.as_str()) => {
                    for (f, fv) in fields {
                        inner.insert(f.clone(), fv.clone());
                    }
                }
                _ => {
                    b.insert(k.clone(), v.clone());
                }
            }
        }
    }
}

/// The fields of `brush.options` that choose a Pattern brush's tiles, each with the definition field of the tile's art.
const TILES: [(&str, &str); 5] = [
    ("side_tile", "side"),
    ("outer_corner_tile", "outer_corner"),
    ("inner_corner_tile", "inner_corner"),
    ("start_tile", "start"),
    ("end_tile", "end"),
];

/// The parameter error of command `cmd` for a field of `params` that a brush of type `ty` does not take, in
/// `colorization` and an Art brush's `scale` too. `more` names the fields that the command reads beside those of the
/// definition. The `name` that `brush.get` gives passes here ([`check_name`]), and so does its `type` when it is `ty`.
/// In a saved step every field passes.
fn check_fields(cmd: &str, ty: &str, params: &Value, more: &[&str]) -> Result<()> {
    if params.is_null() || is_reading_saved_step() {
        return Ok(());
    }
    let Value::Object(given) = params else { return Err(bad(cmd, "`params` must be an object")) };
    let mut keys = [brush::definition_keys(ty), more].concat();
    let why = format!("the params of a {ty} brush are: {}", keys.join(", "));
    keys.extend(["name", "type"]);
    check_option_keys(cmd, "params.", given, &keys, &why, &field_trees())?;
    match given.get("type").filter(|other| !other.is_null() && other.as_str() != Some(ty)) {
        Some(other) => Err(bad(cmd, format!("`params.type` is {other}, but the type of the brush is {ty}, and a brush keeps its type"))),
        None => Ok(()),
    }
}

/// The parameter error of command `cmd` for a `name` in `params` that is none of `names`: `key` is the parameter that
/// sets the name of the brush. White space around a name is left aside, as a brush takes its name without it. In a
/// saved step every name passes.
fn check_name(cmd: &str, params: &Value, names: &[&str], key: &str) -> Result<()> {
    match params.get("name").filter(|name| !name.is_null() && !is_reading_saved_step()) {
        Some(name) if !names.iter().any(|known| name.as_str().map(str::trim) == Some(known.trim())) => {
            Err(bad(cmd, format!("`params.name` does not set the name of a brush; use `{key}`")))
        }
        _ => Ok(()),
    }
}

/// The parameter error of command `cmd` for a field of `params` that sets the art, frame, swatch or source of a tile
/// that `params` also chooses ([`TILES`]), when it differs from what the choice gives: the value in `made`, the changed
/// definition, and for the source of a corner that stays `original` the one in `before`, the definition without the
/// change. Numbers are compared by value (`2` and `2.0` are the same). In a saved step every field passes.
fn check_tile_fields(cmd: &str, params: &Value, before: &Value, made: &Value) -> Result<()> {
    if is_reading_saved_step() {
        return Ok(());
    }
    for (tile, art) in TILES {
        let Some(choice) = params.get(tile) else { continue };
        for field in [art.to_string(), format!("{art}_frame"), format!("{art}_swatch"), art.replace("_corner", "_source")] {
            let kept = field.ends_with("_source") && choice == "original";
            let chosen = if kept { &before[&field] } else { &made[&field] };
            if params.get(&field).is_some_and(|value| !same_attr(&field, Some(value), Some(chosen))) {
                return Err(bad(cmd, format!("`params.{field}` has no effect beside `params.{tile}`; give one of them")));
            }
        }
    }
    Ok(())
}

/// The brush fields that are objects, key by key, and the object form of a tile choice ([`TILES`]).
fn field_trees() -> Value {
    let mut trees = json!({
        "colorization": {"method": null, "key": null},
        "scale": {"mode": null, "start": null, "end": null},
    });
    for (tile, _) in TILES {
        trees[tile] = json!({"pattern": null});
    }
    trees
}

/// The brush fields `params` with the key color of their `colorization` read as the Brush Options dialog
/// reads it ([`stored_color_value`]) and held as a color object. A key left out or null stays as it is,
/// and a key that gives no color is an error, except in a saved step, which keeps it as given.
fn with_key_color(params: &Value, cmd: &str) -> Result<Value> {
    let mut params = params.clone();
    if let Some(key) = params.get_mut("colorization").and_then(|c| c.get_mut("key")).filter(|key| !key.is_null()) {
        match stored_color_value(key) {
            Some(color) => *key = json!(color),
            None if is_reading_saved_step() => {}
            None => return Err(bad(cmd, format!("bad color {key}"))),
        }
    }
    Ok(params)
}

/// Sets brush `to` on the strokes in `items` that paint with brush `from`. A renamed brush keeps
/// each stroke's own settings for it; a stroke left without a brush loses them.
fn set_stroke_brush(items: &mut [AppearanceItem], from: &str, to: Option<&str>) {
    for it in items {
        if let AppearanceItem::Stroke(st) = it
            && st.brush.as_deref() == Some(from)
        {
            st.brush = to.map(str::to_string);
            if to.is_none() {
                st.clear_brush_options();
            }
        }
    }
}

/// The appearance of an object and the separate appearance of its type path, if present.
fn own_appearances(n: &Node) -> impl Iterator<Item = &vectorcraft_doc::Appearance> {
    let type_path = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    std::iter::once(&*n.appearance).chain(type_path)
}

/// [`own_appearances`] and the looks its Shaper edits give edges, which a hidden edge takes again
/// when it reappears. A face draws no stroke, so the strokes in a face's look don't count.
fn art_appearances(n: &Node) -> impl Iterator<Item = &vectorcraft_doc::Appearance> {
    own_appearances(n).chain(n.extras().shaper.iter().flat_map(|spec| spec.edge_looks()))
}

/// Whether [`set_brush_in`] has a stroke of brush `name` to change in `n`: every Shaper look counts,
/// also one that is never drawn.
fn holds_brush(n: &Node, name: &str) -> bool {
    let mut hit = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        let looks = m.extras().shaper.iter().flat_map(|spec| spec.looks());
        hit |= own_appearances(m)
            .chain(looks)
            .flat_map(|a| &a.items)
            .any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.as_deref() == Some(name)));
    });
    hit
}

/// Applies [`set_stroke_brush`] to every stroke in `n`, including type paths, Shaper edits and opacity masks.
/// Only the objects that hold such a stroke, and those that hold them, are copied.
fn set_brush_in(n: &mut Node, from: &str, to: Option<&str>) {
    set_stroke_brush(&mut n.appearance.items, from, to);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(appearance) = &mut t.type_path_paint
    {
        set_stroke_brush(&mut appearance.items, from, to);
    }
    if let Some(spec) = n.extras_if_any().and_then(|e| e.shaper.as_deref_mut()) {
        spec.looks_mut().for_each(|look| set_stroke_brush(&mut look.items, from, to));
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && holds_brush(&mask.art, from)
    {
        set_brush_in(Arc::make_mut(&mut mask.art), from, to);
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds_brush(c, from) {
            set_brush_in(Arc::make_mut(c), from, to);
        }
    }
}

/// Returns the art a brush is made of ([`Brush::art`]) for editing.
fn brush_art_mut(b: &mut Brush) -> Vec<&mut Node> {
    use vectorcraft_brush::BrushKind;
    match &mut b.kind {
        BrushKind::Scatter(s) => vec![&mut s.art],
        BrushKind::Art(a) => vec![&mut a.art],
        BrushKind::Pattern(p) => {
            std::iter::once(&mut p.side).chain([&mut p.outer_corner, &mut p.inner_corner, &mut p.start, &mut p.end].into_iter().flatten()).collect()
        }
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => vec![],
    }
}

/// Sets brush `to` (`None`: no brush) on every stroke that paints with brush `from`: in the art
/// (type paths, Shaper edits and opacity masks included), symbols, graph designs, pattern tiles and the
/// tiles that pattern editing's Cancel puts back, graphic styles and the art of the brushes in `lib`.
fn rename_brush_strokes(d: &mut Document, lib: &mut [Brush], from: &str, to: Option<&str>) {
    let trees = d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(d.graph_designs.iter_mut().map(|g| &mut g.art));
    let patterns = d.patterns.iter_mut().chain(d.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()));
    for n in trees.chain(patterns.flat_map(|p| &mut p.art)) {
        if holds_brush(n, from) {
            set_brush_in(Arc::make_mut(n), from, to);
        }
    }
    for g in &mut d.graphic_styles {
        set_stroke_brush(&mut g.appearance.items, from, to);
    }
    for n in lib.iter_mut().flat_map(brush_art_mut) {
        set_brush_in(n, from, to);
    }
}

/// Stores `lib` and applies `renames` as one undo step named `label`.
fn save_library(s: &mut Session, label: &str, mut lib: Vec<Brush>, renames: &[(String, Option<String>)]) -> Result<()> {
    s.edit(label, |d, _| {
        store_library(d, &mut lib, renames, None);
        Ok(())
    })
}

/// [`save_library`] with a new brush at `at`, or with one that was the brush in `was` before. The fields in `was` are
/// those where the command put other art ([`brush::MadeFrom::new_art`]). The symbol sets in art that the brush did not
/// have before get ids of their own ([`own_symbol_sets`]).
fn save_brush_art(
    s: &mut Session,
    label: &str,
    mut lib: Vec<Brush>,
    (at, was): (usize, Option<(&Brush, &[&str])>),
    renames: &[(String, Option<String>)],
) -> Result<()> {
    s.edit(label, |d, _| {
        let mut new_art = None;
        if let Some(b) = lib.get_mut(at) {
            new_art = was.map(|(_, fields)| (b.name.clone(), fields));
            own_symbol_sets(d, b, was.map(|(was, _)| was));
        }
        store_library(d, &mut lib, renames, new_art.as_ref().map(|(name, fields)| (name.as_str(), *fields)));
        Ok(())
    })
}

/// Gives the symbol sets in the art that `b` did not have as `was` ids of their own. The art of a new brush has
/// the ids of the objects it was made of, whose sets keep their Symbol Set Densities under those ids; the
/// brush's sets take the densities they have then. The densities of all art are found before a set takes a new
/// id, which can be the id of a set in art after it.
fn own_symbol_sets(d: &mut Document, b: &mut Brush, was: Option<&Brush>) {
    let kept = was.map(Brush::art).unwrap_or_default();
    let new_art = b.art_mut().into_iter().filter(|art| !kept.contains(&&**art));
    let new_art: Vec<_> = new_art.map(|art| (d.set_densities_for_brush(art), art)).collect();
    for (densities, art) in new_art {
        if let Some(own) = d.with_own_symbol_sets(art, &densities) {
            *art = own;
        }
    }
}

/// Gives `b`, the brush `was` of `d` with other options, the art of `was` where its art differs in ids only: a
/// pattern chosen again as a tile has the ids that [`own_symbol_sets`] replaced in the tile. Art whose symbol
/// sets have other densities stays.
fn keep_same_art(d: &Document, b: &mut Brush, was: &Brush) {
    let had = was.art();
    for art in b.art_mut() {
        if had.contains(&&*art) {
            continue;
        }
        let densities = d.set_densities_for_brush(art);
        let same = had.iter().find(|had| same_brush_art(had, art) && d.has_set_densities([(**had, &*art)], &densities));
        if let Some(same) = same {
            *art = Node::clone(same);
        }
    }
}

/// Is `had`, the art of a brush, what the brush would store for `art`, whatever ids the objects of each have? Both
/// draw the same, and their effects have the same settings once the symbol sets of `art` have the values that
/// [`own_symbol_sets`] gives them. A Transform effect with Random off is not the same as a random one that draws
/// with its values.
fn same_brush_art(had: &Node, art: &Node) -> bool {
    use crate::cmd::clipboard::resources::{same_but_ids, same_definition, same_wrapped_now};
    let [had, art] = [had, art].map(|n| [Arc::new(n.clone())]);
    let same_settings = |art: &[Arc<Node>]| same_but_ids(&had, art) || same_wrapped_now(&had, art, same_but_ids);
    same_definition(&had, &art) && (same_settings(&art) || same_settings(&vectorcraft_doc::with_settled_symbol_sets(&art)))
}

/// Stores `lib` in `d` ([`brush::store_from`]) and applies `renames` to its strokes and its current brush. `new_art`
/// has the name of a brush that got other art and [`brush::MadeFrom::new_art`] for it.
fn store_library(d: &mut Document, lib: &mut [Brush], renames: &[(String, Option<String>)], new_art: Option<(&str, &[&str])>) {
    for (from, to) in renames {
        rename_brush_strokes(d, lib, from, to.as_deref());
        if brush::current(d).as_deref() == Some(from.as_str()) {
            match to {
                Some(t) => d.unknown.insert(brush::CURRENT_KEY.into(), json!(t)),
                None => d.unknown.remove(brush::CURRENT_KEY),
            };
        }
    }
    let renamed = renames.iter().filter_map(|(from, to)| Some((from.as_str(), to.as_deref()?)));
    let mut made_from: Vec<brush::MadeFrom<'_>> = renamed.map(|(stored, name)| brush::MadeFrom { stored, name, new_art: &[] }).collect();
    if let Some((name, new_art)) = new_art {
        match made_from.iter_mut().find(|made| made.name == name) {
            Some(made) => made.new_art = new_art,
            None => made_from.push(brush::MadeFrom { stored: name, name, new_art }),
        }
    }
    brush::store_from(d, lib, &made_from);
}

pub(super) fn brush_new(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.new";
    let ty = str_param(p, "type").ok_or_else(|| bad(C, "missing `type`"))?;
    let art_key = match ty {
        "calligraphic" | "bristle" => None,
        "scatter" | "art" => Some("art"),
        "pattern" => Some("side"),
        o => return Err(bad(C, format!("unknown brush type `{o}`"))),
    };
    // Checked for a brush that takes no art from the document too.
    given_objects(s, p, C)?;
    let d = &s.doc()?.doc;
    let mut lib = brush::library(d);
    let given = trimmed_param(p, "name", C)?;
    let base_name = given.map_or_else(|| format!("New {} Brush", ty[..1].to_uppercase() + &ty[1..]), str::to_string);
    let name = brush::unique_name(d, &lib, &base_name);
    if ty == "bristle" {
        bristle_name_fits(C, &name)?;
    }
    let mut v = json!({"name": name, "type": ty});
    if let Some(params) = p.get("params") {
        check_fields(C, ty, params, &[])?;
        // A definition that `brush.get` gave has the name of its own brush, and `name` names the new one.
        given.map_or_else(|| check_name(C, params, &[], "name"), |_| Ok(()))?;
        merge(&mut v, &with_key_color(params, C)?);
        v["name"] = json!(name);
        v["type"] = json!(ty);
    }
    if let Some(k) = art_key
        && v.get(k).is_none()
    {
        let art = selection_art(s, p, C)?.ok_or_else(|| bad(C, format!("{ty} brushes need selected art (or params.{k})")))?;
        if !has_width(&art, &s.doc()?.doc.symbol_boxes()) {
            return Err(bad(C, "the selected art has no width"));
        }
        v[k] = brush::art_json(art);
    }
    lib.push(parse_brush(C, v)?);
    let at = lib.len() - 1;
    save_brush_art(s, "New Brush", lib, (at, None), &[])?;
    Ok(json!({ "name": name }))
}

/// Whether art `n` has width for a brush to be made of, with symbol instances measured by their
/// symbols' art in `symbols`.
fn has_width(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> bool {
    n.geometric_bounds_with(symbols).is_some_and(|b| b.width() > 1e-6)
}

/// Refuses `name` for a bristle brush when it has more than [`Bristle::MAX_NAME_CHARS`] characters.
fn bristle_name_fits(cmd: &str, name: &str) -> Result<()> {
    let (count, max) = (name.chars().count(), Bristle::MAX_NAME_CHARS);
    if count > max {
        return Err(bad(cmd, format!("a bristle brush name can have at most {max} characters: `{name}` has {count}")));
    }
    Ok(())
}

/// A brush definition from command params, its values kept within their ranges ([`Brush::from_json`]).
fn parse_brush(cmd: &str, v: Value) -> Result<Brush> {
    Brush::from_json(v).map_err(|e| bad(cmd, format!("invalid brush: {e}")))
}

/// The warning when Expand Strokes left strokes without their brush instead: type, clipping paths,
/// live objects, styles, symbols and patterns can't hold brush art in place of a stroke.
const STROKES_MADE_PLAIN: &str = "Some strokes that used the deleted brushes can't be expanded, so they became plain strokes";

pub(super) fn brush_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.delete";
    let names = names_param(p, C)?;
    let expand = switch_or(p, "expandStrokes", false, C)?;
    let mut lib = brush::library(&s.doc()?.doc);
    if let Some(name) = names.iter().find(|n| !lib.iter().any(|b| &b.name == *n)) {
        return Err(bad(C, format!("no brush named `{name}`")));
    }
    lib.retain(|b| !names.contains(&b.name));
    let renames: Vec<(String, Option<String>)> = names.iter().map(|n| (n.clone(), None)).collect();
    if !expand {
        save_library(s, "Delete Brush", lib, &renames)?;
        return ok();
    }
    super::super::pathops::with_trim_param(s, p, C, |s| expand_and_delete(s, &names, lib, &renames))
}

/// `brush.delete` of `names` with `expandStrokes`: `lib` is the library without them.
fn expand_and_delete(s: &mut Session, names: &[String], mut lib: Vec<Brush>, renames: &[(String, Option<String>)]) -> Result<Value> {
    // Each stroke expands with its own object's size and paint, so Global Edit gives the art of one
    // member to no other, and a member that became brush art leaves it.
    let mut global_edit = s.doc_mut()?.global_edit.take();
    let before = global_edit.is_some().then(|| s.doc().map(|st| st.doc.clone())).transpose()?;
    // Pixels are drawn when an object with raster effects expands.
    let (expanded, mut warnings) = crate::cmd::rasterfx::with_render_warnings(|| {
        // test-lint: allow kept-box the strokes of objects in an envelope do not expand
        s.edit("Delete Brush", |d, _| {
            let wrap_dropped = crate::cmd::effectcmd::expand_brush_strokes(d, names)?;
            let plain = referenced_brush_names(d, &lib).filter(|n| names.contains(n)).count();
            store_library(d, &mut lib, renames, None);
            Ok((plain, wrap_dropped))
        })
    });
    let st = s.doc_mut()?;
    if let (Some(ge), Some(before)) = (&mut global_edit, &before) {
        ge.members.retain(|(id, _)| st.doc.node(*id).zip(before.node(*id)).is_some_and(|(now, was)| now.kind == was.kind));
    }
    st.global_edit = global_edit.filter(|ge| ge.members.len() > 1);
    let (plain, wrap_dropped) = expanded?;
    if plain > 0 {
        warnings.push(STROKES_MADE_PLAIN);
    }
    if wrap_dropped {
        warnings.push(crate::cmd::textwrap_results::WRAPS_DROPPED);
    }
    let mut out = json!({ "plainStrokes": plain });
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}

/// Moves the brushes in `name` or `names`, in that order, to index `to` among the brushes of their
/// type in library order: before the first brush of that type at or after `to` that isn't moving,
/// else after the last brush of that type that isn't moving. Brushes of different types, or a `type`
/// that isn't theirs, are an error. A move that leaves the order as it was records no undo step.
pub(super) fn brush_move(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.move";
    const WITHIN: &str = "brushes move only within their type";
    let names = names_param(p, C)?;
    check_numbers(p, &["to"], C)?;
    let to = match crate::cmd::given(p, "to") {
        Some(v) => Some(v.as_u64().map(|i| usize::try_from(i).unwrap_or(usize::MAX)).ok_or_else(|| bad(C, "`to` must be a whole number"))?),
        None => None,
    };
    let old = brush::library(&s.doc()?.doc);
    let mut lib = old.clone();
    // `names_param` refuses an empty list, so the loop sets `kind`.
    let mut kind = "";
    for name in &names {
        let b = lib.iter().find(|b| &b.name == name).ok_or_else(|| bad(C, format!("no brush named `{name}`")))?;
        if !kind.is_empty() && kind != b.kind.type_id() {
            return Err(bad(C, WITHIN));
        }
        kind = b.kind.type_id();
    }
    if crate::cmd::given(p, "type").is_some_and(|t| t.as_str() != Some(kind)) {
        return Err(bad(C, WITHIN));
    }
    let same: Vec<&Brush> = lib.iter().filter(|b| b.kind.type_id() == kind).collect();
    let before = anchor(&same, to, &names, |b| &b.name);
    let first = lib.iter().position(|b| names.contains(&b.name)).unwrap_or(lib.len());
    let mut items = vec![];
    for name in &names {
        if let Some(i) = lib.iter().position(|b| &b.name == name) {
            items.push(lib.remove(i));
        }
    }
    let at = match before {
        Some(a) => lib.iter().position(|b| b.name == a),
        None => lib.iter().rposition(|b| b.kind.type_id() == kind).map(|i| i + 1),
    };
    let at = at.unwrap_or(first).min(lib.len());
    lib.splice(at..at, items);
    if lib != old {
        save_library(s, "Move Brush", lib, &[])?;
    }
    Ok(json!({ "moved": names.len() }))
}

/// Adds a copy of each brush in `name` or `names` at the end of the library. `newName`, given
/// without `names`, names the copy.
pub(super) fn brush_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.duplicate";
    let names = names_param(p, C)?;
    let given = trimmed_param(p, "newName", C)?.filter(|_| p.get("names").is_none());
    let d = &s.doc()?.doc;
    let before = brush::library(d);
    let mut lib = before.clone();
    let mut out = vec![];
    for name in &names {
        let mut b = before.iter().find(|b| &b.name == name).cloned().ok_or_else(|| bad(C, format!("no brush named `{name}`")))?;
        let new_name = given.map_or_else(|| format!("{} copy", name.trim()), str::to_string);
        b.name = brush::unique_name(d, &lib, &new_name);
        out.push(b.name.clone());
        lib.push(b);
    }
    s.edit("Duplicate Brush", |d, _| {
        lib.iter_mut().skip(before.len()).for_each(|b| own_symbol_sets(d, b, None));
        let copies: Vec<brush::MadeFrom<'_>> = names.iter().zip(&out).map(|(stored, name)| brush::MadeFrom { stored, name, new_art: &[] }).collect();
        brush::store_from(d, &lib, &copies);
        Ok(())
    })?;
    Ok(if p.get("names").is_some() { json!({ "names": out }) } else { json!({ "name": out.first() }) })
}

/// Adds the names of the brushes the strokes of `items` paint with to `out`.
fn stroke_brushes(items: &[AppearanceItem], out: &mut Vec<String>) {
    for it in items {
        if let AppearanceItem::Stroke(st) = it
            && let Some(b) = &st.brush
        {
            out.push(b.clone());
        }
    }
}

/// Adds the brush names used by strokes in `n`, including type paths, Shaper edits and opacity masks, to `out`.
fn art_brushes(n: &Node, out: &mut Vec<String>) {
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        for appearance in art_appearances(m) {
            stroke_brushes(&appearance.items, out);
        }
    });
}

/// The brushes no stroke paints with. Strokes in the art (type paths, Shaper edits and opacity masks
/// included), symbols, graph designs, pattern tiles and the tiles that pattern editing's Cancel puts back,
/// and graphic styles count, and so do the strokes in the art of every brush that a counted stroke paints with.
pub(super) fn brush_unused(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let lib = brush::library(d);
    let names = brush_unused_in(d, &lib);
    Ok(json!({ "names": names }))
}

/// The brushes of `lib` no stroke in `d` paints with, in library order ([`brush_unused`]).
fn brush_unused_in(d: &Document, lib: &[Brush]) -> Vec<String> {
    let used = brushes_in_use(d, lib);
    lib.iter().map(|b| b.name.clone()).filter(|n| !used.contains(n)).collect()
}

/// Delete the brushes no stroke paints with ([`brush_unused`]) → how many went. The art of an unused
/// symbol counts as a use, as it does in the panel, so unused symbols go first. The other stored
/// entries stay as they are, those that can't be read as brushes included ([`brush::store`]).
pub(in crate::cmd) fn delete_unused_brushes(d: &mut Document) -> usize {
    let mut lib = brush::library(d);
    let used = brushes_in_use(d, &lib);
    let all = lib.len();
    lib.retain(|b| used.contains(&b.name));
    let count = all - lib.len();
    if count == 0 {
        return 0;
    }
    if brush::current(d).is_some_and(|name| !used.contains(&name)) {
        d.unknown.remove(brush::CURRENT_KEY);
    }
    brush::store(d, &lib);
    count
}

/// The art of the brushes that strokes in `lib`'s document `d` paint with ([`brush_unused`]).
pub(in crate::cmd) fn used_brush_art<'a>(d: &Document, lib: &'a [Brush]) -> Vec<&'a Node> {
    let used = brushes_in_use(d, lib);
    lib.iter().filter(|b| used.contains(&b.name)).flat_map(Brush::art).collect()
}

/// The brush names the strokes of `d` paint with, counted as [`brush_unused`] counts them, with the
/// art of the brushes of `lib` they name. Names that `lib` has no brush for are included.
fn brushes_in_use(d: &Document, lib: &[Brush]) -> BTreeSet<String> {
    let mut todo = document_stroke_brushes(d);
    let mut used = BTreeSet::new();
    while let Some(name) = todo.pop() {
        if !used.contains(&name) {
            lib.iter().filter(|b| b.name == name).flat_map(Brush::art).for_each(|n| art_brushes(n, &mut todo));
            used.insert(name);
        }
    }
    used
}

/// All brush names referenced by document strokes, including those in the art of every stored brush.
pub(crate) fn referenced_brush_names(d: &Document, lib: &[Brush]) -> impl Iterator<Item = String> {
    let mut names = document_stroke_brushes(d);
    lib.iter().flat_map(Brush::art).for_each(|n| art_brushes(n, &mut names));
    names.into_iter()
}

/// The names referenced outside brush definitions, including names in graphic styles.
fn document_stroke_brushes(d: &Document) -> Vec<String> {
    let mut names = vec![];
    let trees = d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(d.graph_designs.iter().map(|g| &g.art));
    let patterns = d.patterns.iter().chain(d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()));
    trees.chain(patterns.flat_map(|p| &p.art)).for_each(|n| art_brushes(n, &mut names));
    d.graphic_styles.iter().for_each(|g| stroke_brushes(&g.appearance.items, &mut names));
    names
}

/// Refuses `nn` as the new name of a brush of `d` when another brush in `lib`, the library, has it, or a
/// stored one that can't be read ([`brush::stored_names`]).
fn name_is_free(cmd: &str, d: &Document, lib: &[Brush], nn: &str) -> Result<()> {
    if lib.iter().any(|b| b.name == nn) {
        return Err(bad(cmd, format!("a brush named `{nn}` exists")));
    }
    if brush::stored_names(d).any(|name| name == nn) {
        return Err(bad(cmd, format!("the document has a brush named `{nn}` that this version can't read")));
    }
    Ok(())
}

pub(super) fn brush_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.options";
    let name = name_param(p, C)?.to_string();
    let mut lib = brush::library(&s.doc()?.doc);
    let i = lib.iter().position(|b| b.name == name).ok_or_else(|| bad(C, format!("no brush named `{name}`")))?;
    let mut v = serde_json::to_value(&lib[i]).unwrap_or_default();
    if let Some(params) = p.get("params") {
        let original = v.clone();
        let ty = lib[i].kind.type_id();
        let tile_fields = if ty == "pattern" { TILES.map(|(tile, _)| tile).to_vec() } else { vec![] };
        check_fields(C, ty, params, &tile_fields)?;
        check_name(C, params, &[name.as_str(), trimmed_param(p, "newName", C)?.unwrap_or(&name)], "newName")?;
        merge(&mut v, &with_key_color(params, C)?);
        if ty == "pattern" {
            // Resolve all Original choices against the brush before any tile can clear the art
            // another corner borrows. Keep the matching frame with each copied tile.
            let originals: Vec<_> = TILES
                .iter()
                .map(|(_, art)| {
                    let from = if art.ends_with("corner")
                        && original.get(art).is_none_or(Value::is_null)
                        && original.get(if *art == "outer_corner" { "outer_source" } else { "inner_source" }).is_none_or(Value::is_null)
                    {
                        if *art == "outer_corner" { "inner_corner" } else { "outer_corner" }
                    } else {
                        *art
                    };
                    (original.get(from).cloned().unwrap_or(Value::Null), original.get(format!("{from}_frame")).cloned().unwrap_or(Value::Null))
                })
                .collect();
            for ((tile, art), (original_art, original_frame)) in TILES.into_iter().zip(originals) {
                let frame = format!("{art}_frame");
                let swatch = format!("{art}_swatch");
                let Some(choice) = params.get(tile) else {
                    if params.get(art).is_some() {
                        if params.get(frame.as_str()).is_none() {
                            v[frame.as_str()] = Value::Null;
                        }
                        if params.get(swatch.as_str()).is_none() {
                            v[swatch.as_str()] = Value::Null;
                        }
                    }
                    continue;
                };
                let (choice, swatch_only) = if let Some(name) = choice.as_object() {
                    (name.get("pattern").and_then(Value::as_str).ok_or_else(|| bad(C, "invalid pattern tile choice"))?, true)
                } else {
                    (choice.as_str().ok_or_else(|| bad(C, "invalid pattern tile choice"))?, false)
                };
                if art == "side" && choice == "none" && !swatch_only {
                    return Err(bad(C, "You must choose a side pattern."));
                }
                if choice == "original" && !swatch_only {
                    v[art] = original_art;
                    v[frame.as_str()] = original_frame;
                    v[swatch.as_str()] = Value::Null;
                } else if !swatch_only && (choice == "none" || (art.ends_with("corner") && brush::CornerSource::parse(choice).is_some())) {
                    v[art] = Value::Null;
                    v[frame.as_str()] = Value::Null;
                    v[swatch.as_str()] = Value::Null;
                    if art.ends_with("corner") {
                        v[if art == "outer_corner" { "outer_source" } else { "inner_source" }] = json!(choice);
                    }
                } else {
                    let pattern = s.doc()?.doc.pattern(choice).ok_or_else(|| bad(C, format!("no pattern named `{choice}`")))?;
                    let copy = Node::new(NodeId(0), NodeKind::Group { children: pattern.art.clone(), clip: false });
                    v[art] = brush::art_json(copy);
                    v[frame.as_str()] = serde_json::to_value(pattern.tile).unwrap_or_default();
                    v[swatch.as_str()] = json!(choice);
                    if art.ends_with("corner") {
                        v[if art == "outer_corner" { "outer_source" } else { "inner_source" }] = Value::Null;
                    }
                }
            }
            check_tile_fields(C, params, &original, &v)?;
        }
    }
    let new_name = trimmed_param(p, "newName", C)?.filter(|n| *n != name).map(str::to_string);
    if let Some(nn) = &new_name {
        name_is_free(C, &s.doc()?.doc, &lib, nn)?;
        // A `newName` that only trims the white space around the saved name is taken at any length.
        if matches!(lib[i].kind, BrushKind::Bristle(_)) && nn != name.trim() {
            bristle_name_fits(C, nn)?;
        }
        v["name"] = json!(nn);
    } else {
        v["name"] = json!(name);
    }
    v["type"] = json!(lib[i].kind.type_id());
    let mut edited = parse_brush(C, v)?;
    keep_same_art(&s.doc()?.doc, &mut edited, &lib[i]);
    let out = edited.name.clone();
    // Options that leave the brush as it is change nothing and add no undo step.
    if new_name.is_none() && edited == lib[i] {
        return Ok(json!({ "name": out }));
    }
    let was = std::mem::replace(&mut lib[i], edited);
    let new_art = lib[i].new_art(&was);
    let rename = new_name.map(|nn| (name, Some(nn)));
    save_brush_art(s, "Brush Options", lib, (i, Some((&was, new_art.as_slice()))), rename.as_slice())?;
    Ok(json!({ "name": out }))
}

/// Options of Selected Object: set the brush settings of the brushed strokes of the selected paths
/// (or `ids`) on those strokes only, leaving the brush as it is. `params` adds to each stroke's
/// own settings, `reset` clears them; without either, nothing changes and the settings are given.
pub(super) fn brush_object_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.objectOptions";
    let params = match p.get("params").map(|params| with_key_color(params, C)).transpose()? {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(o)) => o,
        Some(_) => {
            let key = "params";
            return Err(bad(C, format!("`{key}` must be an object")));
        }
    };
    let profile_source = given(p, "useWidthProfile").map(|_| switch_or(p, "useWidthProfile", false, C)).transpose()?;
    let reset = switch_or(p, "reset", false, C)?;
    if reset && (!params.is_empty() || profile_source.is_some()) {
        return Err(bad(C, "`reset` cannot be combined with `params` or `useWidthProfile`"));
    }
    let d = &s.doc()?.doc;
    let lib = brush::library(d);
    let ids = brush_targets(d, &roots(s, p)?);
    // Each brushed stroke: its path, its place in the appearance, its brush and its settings now.
    let mut strokes = vec![];
    for id in &ids {
        let Some(n) = d.node(*id) else { continue };
        for (i, it) in n.appearance.items.iter().enumerate() {
            let AppearanceItem::Stroke(st) = it else { continue };
            if let Some(b) = st.brush.as_deref().and_then(|name| lib.iter().find(|b| b.name == name)) {
                strokes.push((*id, i, b, &st.brush_options, st.brush_uses_width_profile, st.profile.is_some()));
            }
        }
    }
    let Some(&(_, _, first, _, first_profile_source, first_has_profile)) = strokes.first() else {
        return Err(bad(C, "no path painted with a brush is selected"));
    };
    if strokes.iter().any(|(_, _, b, ..)| b.kind.type_id() != first.kind.type_id()) {
        return Err(bad(C, "the selected paths are painted with brushes of different types"));
    }
    // Only a bristle brush has none.
    if first.kind.stroke_option_keys().is_empty() {
        return Err(bad(C, "a bristle brush has no options of its own on a path"));
    }
    first.kind.check_stroke_options_set(&params).map_err(|e| bad(C, e))?;
    if !is_reading_saved_step() {
        // The names of the fields are checked above, so this finds a key inside `colorization`.
        check_option_keys(C, "params.", &params, first.kind.stroke_option_keys(), "", &field_trees())?;
    }
    let takes_profile = first.kind.takes_width_profile();
    if profile_source.is_some() && !takes_profile {
        return Err(bad(C, "this brush does not take width profiles"));
    }
    let can_use_profile = takes_profile && strokes.iter().all(|(_, _, _, _, _, has_profile)| *has_profile);
    let can_stop_using_profile = takes_profile && strokes.iter().any(|(_, _, _, _, uses_profile, has_profile)| *uses_profile && *has_profile);
    let mixed_profile_source =
        can_stop_using_profile && strokes.iter().any(|(_, _, _, _, uses_profile, has_profile)| !(*uses_profile && *has_profile));
    if profile_source == Some(true) && !can_use_profile {
        return Err(bad(C, "each selected brush stroke needs a width profile"));
    }
    let out: Vec<NodeId> = ids.iter().copied().filter(|id| strokes.iter().any(|(s, ..)| s == id)).collect();
    // Without params or reset the settings are only given: nothing is normalized or changed.
    if !reset && params.is_empty() && profile_source.is_none() {
        let own: serde_json::Map<String, Value> =
            strokes[0].3.iter().filter(|(k, _)| first.kind.holds_stroke_option(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        return Ok(
            json!({ "ids": ids_json(&out), "changed": [], "options": own, "useWidthProfile": takes_profile && first_has_profile && first_profile_source, "canUseWidthProfile": can_use_profile, "canStopUsingWidthProfile": can_stop_using_profile, "mixedWidthProfileSource": mixed_profile_source }),
        );
    }
    let mut changes = vec![];
    let mut options = None;
    let mut first_use_profile = first_profile_source;
    let mut active_profiles = 0;
    for (id, i, b, own, uses_profile, has_profile) in &strokes {
        let next = if reset {
            serde_json::Map::new()
        } else {
            // Settings saved for another type of brush are left out.
            let mut merged: serde_json::Map<String, Value> =
                own.iter().filter(|(k, _)| b.kind.holds_stroke_option(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
            let was = merged.clone();
            // A colorization object changes only the fields it gives, and a null item of an
            // array keeps the stroke's own item (else the brush's).
            for (k, v) in &params {
                let next = match (merged.get(k), v) {
                    (Some(Value::Object(mine)), Value::Object(fields)) if k == "colorization" => {
                        let mut c = mine.clone();
                        c.extend(fields.clone());
                        Value::Object(c)
                    }
                    (Some(mine), _) => brush::keep_items(v, mine),
                    (None, _) => v.clone(),
                };
                merged.insert(k.clone(), next);
            }
            keep_drawn_modes(b, &was, &params, &mut merged);
            keep_second_value(b, &was, &params, &mut merged);
            let mut next = b.stroke_options_that_differ(&merged).map_err(|e| bad(C, e))?;
            // An art scale of the stroke's own isn't set here: it stays, also where it is the brush's.
            next.extend(was.get(brush::ART_SCALE).map(|scale| (brush::ART_SCALE.to_string(), scale.clone())));
            next
        };
        let use_profile = if reset { false } else { profile_source.unwrap_or(*uses_profile) };
        active_profiles += usize::from(takes_profile && use_profile && *has_profile);
        options.get_or_insert_with(|| {
            first_use_profile = use_profile;
            next.clone()
        });
        if &next != *own || use_profile != *uses_profile {
            changes.push((*id, *i, next, use_profile));
        }
    }
    let mixed_profile_source = active_profiles > 0 && active_profiles != strokes.len();
    let changed: Vec<NodeId> = ids.iter().copied().filter(|id| changes.iter().any(|(c, ..)| c == id)).collect();
    if !changes.is_empty() {
        s.edit("Options of Selected Object", |d, _| {
            for (id, i, next, use_profile) in changes {
                if let Some(AppearanceItem::Stroke(st)) = d.node_mut(id).and_then(|n| n.appearance.items.get_mut(i)) {
                    st.brush_options = next;
                    st.brush_uses_width_profile = use_profile;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({
        "ids": ids_json(&out),
        "changed": ids_json(&changed),
        "options": options.unwrap_or_default(),
        "useWidthProfile": takes_profile && first_has_profile && first_use_profile,
        "canUseWidthProfile": can_use_profile,
        "canStopUsingWidthProfile": active_profiles > 0,
        "mixedWidthProfileSource": mixed_profile_source,
    }))
}

/// The modes brush `b` draws with, for a Calligraphic or a Scatter brush.
fn drawn_modes(b: &Brush) -> Option<Vec<Value>> {
    let modes = match &b.kind {
        BrushKind::Calligraphic(c) => serde_json::to_value(c.modes()),
        BrushKind::Scatter(s) => serde_json::to_value(s.modes()),
        _ => return None,
    };
    match modes {
        Ok(Value::Array(m)) => Some(m),
        _ => None,
    }
}

/// Keep each mode a stroke of brush `b` draws with (with its own settings `was`) that `params`
/// does not set (no `modes`, or a `null` item) and that `merged`, its settings with `params`,
/// would change. A mode the stroke leaves to its values follows them, so without this a changed
/// variation or range would also change the mode.
fn keep_drawn_modes(
    b: &Brush,
    was: &serde_json::Map<String, Value>,
    params: &serde_json::Map<String, Value>,
    merged: &mut serde_json::Map<String, Value>,
) {
    let given = match params.get("modes") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(m)) => m.clone(),
        // A value of the wrong kind is refused when the settings are checked.
        Some(_) => return,
    };
    let (Some(before), Some(after)) =
        (b.with_stroke_options(was).ok().as_ref().and_then(drawn_modes), b.with_stroke_options(merged).ok().as_ref().and_then(drawn_modes))
    else {
        return;
    };
    if before == after {
        return;
    }
    let kept = before.into_iter().zip(after).enumerate().map(|(j, (w, a))| if given.get(j).is_some_and(|g| !g.is_null()) { a } else { w }).collect();
    merged.insert("modes".into(), Value::Array(kept));
}

/// Keep the second value a stroke of brush `b` draws with (with its own settings `was`) when
/// `params` sets the first and not the second: an art brush's `width` and `width_max`, a pattern
/// brush's `scale` and `scale_max`. Without a second value of its own the second value is the
/// first, so without this a changed first value would also change the second.
fn keep_second_value(
    b: &Brush,
    was: &serde_json::Map<String, Value>,
    params: &serde_json::Map<String, Value>,
    merged: &mut serde_json::Map<String, Value>,
) {
    let (first, second) = match b.kind {
        BrushKind::Art(_) => ("width", "width_max"),
        BrushKind::Pattern(_) => ("scale", "scale_max"),
        _ => return,
    };
    if params.get(first).is_none_or(Value::is_null) || params.get(second).is_some_and(|m| !m.is_null()) {
        return;
    }
    // The first value, the second value of its own, and whether the value follows the pen.
    let values = |o: &serde_json::Map<String, Value>| match b.with_stroke_options(o).ok().map(|b| b.kind) {
        Some(BrushKind::Art(a)) => Some((a.width, a.width_max, a.width_mode.is_some_and(|m| m.follows_pen()))),
        Some(BrushKind::Pattern(p)) => Some((p.scale, p.scale_max, p.scale_mode.is_some_and(|m| m.follows_pen()))),
        _ => None,
    };
    let (Some(before), Some(after)) = (values(was), values(merged)) else { return };
    // Only a value that followed the pen has a second value, and only one that still does uses it.
    if before.1.is_none() && before.2 && after.2 && after.0 != before.0 {
        merged.insert(second.into(), json!(before.0));
    }
}

/// The name `brush.placeArt` gives each pattern brush tile it places, by tile, in the order it
/// places them; `brush.replaceArt` reads a group of that name as that tile.
const TILE_NAMES: [&str; 5] = ["Side Tile", "Outer Corner Tile", "Inner Corner Tile", "Start Tile", "End Tile"];

/// The space between the pattern brush tiles `brush.placeArt` places, in points.
const TILE_GAP: f64 = 10.0;

/// The message for a brush that is not made of art.
fn no_art(name: &str) -> String {
    format!("`{name}` has no art (only scatter, art and pattern brushes do)")
}

/// Tile `i` of `p` ([`TILE_NAMES`] order): its art and its repeat frame, when it has art.
fn tile(p: &brush::PatternBrush, i: usize) -> Option<(&Node, Option<craft_geom::Rect>)> {
    match i {
        0 => Some((&p.side, p.side_frame)),
        1 => p.outer_corner.as_ref().map(|n| (n, p.outer_corner_frame)),
        2 => p.inner_corner.as_ref().map(|n| (n, p.inner_corner_frame)),
        3 => p.start.as_ref().map(|n| (n, p.start_frame)),
        _ => p.end.as_ref().map(|n| (n, p.end_frame)),
    }
}

/// Gives tile `i` of `p` ([`TILE_NAMES`] order) the art `art` and the repeat frame `frame`. The tile
/// no longer comes from a pattern swatch, and a corner draws its own art.
fn set_tile(p: &mut brush::PatternBrush, i: usize, art: Node, frame: Option<craft_geom::Rect>) {
    match i {
        0 => (p.side, p.side_frame, p.side_swatch) = (art, frame, None),
        1 => (p.outer_corner, p.outer_corner_frame, p.outer_corner_swatch, p.outer_source) = (Some(art), frame, None, None),
        2 => (p.inner_corner, p.inner_corner_frame, p.inner_corner_swatch, p.inner_source) = (Some(art), frame, None, None),
        3 => (p.start, p.start_frame, p.start_swatch) = (Some(art), frame, None),
        _ => (p.end, p.end_frame, p.end_swatch) = (Some(art), frame, None),
    }
}

/// The art `brush.placeArt` places for brush `b`, in the brush's own coordinates: a scatter or art
/// brush's art, or a pattern brush's tiles in a row, each in a group named for its tile
/// ([`TILE_NAMES`]), with an unpainted rectangle at the back of a tile that has a repeat frame
/// marking that frame. `None` for a brush that is not made of art. Symbol instances in the art are
/// measured by their symbols' art in `symbols`.
fn placed_art(b: &Brush, symbols: &vectorcraft_doc::SymbolBoxes) -> Option<Node> {
    match &b.kind {
        BrushKind::Scatter(sc) => Some(sc.art.clone()),
        BrushKind::Art(a) => Some(a.art.clone()),
        BrushKind::Pattern(pb) => {
            let mut tiles = vec![];
            let mut x = 0.0;
            for (i, tile_name) in TILE_NAMES.iter().enumerate() {
                let Some((art, frame)) = tile(pb, i) else { continue };
                let mut children = vec![];
                if let Some(f) = frame {
                    let marker =
                        Node::path(NodeId(0), craft_geom::shapes::rectangle(f), vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 1.0));
                    children.push(Arc::new(marker));
                }
                children.push(Arc::new(art.clone()));
                let mut g = Node::group(NodeId(0), children);
                g.name = Some((*tile_name).to_string());
                let Some(r) = g.geometric_bounds_with(symbols) else { continue };
                // Each tile sits right of the one before it, centered on the line y = 0.
                g.transform(craft_geom::Affine::translate((x - r.x0, -r.center().y)), false);
                x += r.width() + TILE_GAP;
                tiles.push(Arc::new(g));
            }
            Some(Node::group(NodeId(0), tiles))
        }
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => None,
    }
}

/// `brush.placeArt`: a copy of the art brush `name` is made of, centered on (`x`, `y`) (default: the
/// center of the first artboard) in the layer new art goes into, and selected, as one undo step.
/// Scatter and art brushes place their art; pattern brushes place their tiles ([`placed_art`]).
pub(super) fn brush_place_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.placeArt";
    let name = name_param(p, C)?.to_string();
    let d = &s.doc()?.doc;
    let center = d.artboards.first().map(|a| a.rect.center()).unwrap_or(super::Point::ZERO);
    let at = super::Point::new(super::number_or(p, "x", center.x, C)?, super::number_or(p, "y", center.y, C)?);
    let b = brush::find(d, &name).ok_or_else(|| bad(C, format!("no brush named `{name}`")))?;
    let symbols = d.symbol_boxes();
    let mut art = placed_art(&b, &symbols).ok_or_else(|| bad(C, no_art(&name)))?;
    // Art in the document: each clip's clipping path on top, marked.
    art.put_clipping_paths(ClippingPathAt::Top);
    if let Some(r) = art.geometric_bounds_with(&symbols) {
        art.transform(craft_geom::Affine::translate(at - r.center()), false);
    }
    let densities = b.art().into_iter().flat_map(|art| d.set_densities_for_brush(art)).collect();
    let parent = s.doc()?.target_parent()?;
    let tiles = matches!(b.kind, BrushKind::Pattern(_));
    let given_xy = crate::cmd::object::gives_xy(p);
    let id = s.edit("Place Brush Art", |d, sel| {
        // The copied symbol sets take the densities of those in the brush.
        let copy = |d: &mut Document, art: &Node| {
            let copy = d.reid_with_connectors(art);
            d.carry_set_densities(art, &copy, &densities);
            copy
        };
        if tiles {
            // Tiles made of the same art have the same ids, which each tile's connectors name.
            for tile in art.children_mut().into_iter().flatten() {
                *tile = Arc::new(copy(d, tile));
            }
            d.set_fresh_id(&mut art);
        } else {
            art = copy(d, &art);
        }
        art.keep_connector_routes();
        let id = art.id;
        d.insert(parent, usize::MAX, art)?;
        crate::cmd::intertwine::check_placed(d, &[id], C)?;
        crate::cmd::object::ensure_placed_on_drawing_area(d, given_xy.then_some(id).as_slice())?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The repeat frame an unpainted rectangle at the back of a tile group marks ([`placed_art`]), and
/// the tile such a rectangle at the back of a pattern's art marks (`object.pattern.replaceArt`): the
/// rectangle's bounds, when `n` is a path of one closed subpath through the four corners of its
/// bounds in order around them (either way), without curves, whose fills and strokes paint nothing
/// and that has no other appearance.
pub(crate) fn frame_marker(n: &Node) -> Option<craft_geom::Rect> {
    let NodeKind::Path { path, guide: false, clipping: false, .. } = &n.kind else { return None };
    let unpainted = n.appearance.effects.is_empty()
        && n.appearance.items.iter().all(|i| match i {
            AppearanceItem::Fill(f) => f.paint.is_none(),
            AppearanceItem::Stroke(st) => st.paint.is_none(),
        });
    let [sp] = path.subpaths.as_slice() else { return None };
    let r = n.geometric_bounds()?;
    let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)];
    let at_corners = sp.anchors.len() == 4
        && sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p)
        && corners.iter().all(|c| sp.anchors.iter().any(|a| (a.p.x, a.p.y) == *c))
        // Each side, the closing one included, joins two corners that share an edge.
        && sp.anchors.iter().zip(sp.anchors.iter().cycle().skip(1)).all(|(a, b)| a.p.x == b.p.x || a.p.y == b.p.y);
    (unpainted && sp.closed && at_corners && r.width() > 1e-9 && r.height() > 1e-9).then_some(r)
}

/// The tiles in `art` for a pattern brush, by tile ([`TILE_NAMES`] order), with their repeat frames:
/// a group named for a tile, as `brush.placeArt` places them, is the art of its tile (an unpainted
/// rectangle at its back marks the tile's frame, [`frame_marker`], and is left out of the art; a
/// group left with one member gives that member), and so is each member of a group whose members
/// are all such groups; any other art is the side tile.
fn tiles_of(art: Node) -> Vec<(usize, Node, Option<craft_geom::Rect>)> {
    let named = |c: &Node| matches!(c.kind, NodeKind::Group { clip: false, .. }) && c.name.as_deref().is_some_and(|n| TILE_NAMES.contains(&n));
    let tiles = match &art.kind {
        _ if named(&art) => vec![Arc::new(art)],
        NodeKind::Group { children, clip: false } if !children.is_empty() && children.iter().all(|c| named(c)) => children.clone(),
        _ => return vec![(0, art, None)],
    };
    let mut out: Vec<(usize, Node, Option<craft_geom::Rect>)> = vec![];
    for t in tiles {
        let Some(i) = t.name.as_deref().and_then(|n| TILE_NAMES.iter().position(|x| *x == n)) else { continue };
        let mut g = (*t).clone();
        let mut frame = None;
        if let NodeKind::Group { children, .. } = &mut g.kind
            && let Some(f) = children.first().and_then(|c| frame_marker(c))
        {
            frame = Some(f);
            children.remove(0);
        }
        g.name = None;
        // The group `brush.placeArt` put around the tile's art: the art itself goes back, so a
        // tile does not gain a group each time it goes out and back.
        if let NodeKind::Group { children, clip: false } = &g.kind
            && let [only] = children.as_slice()
            && g == Node::group(g.id, children.clone())
        {
            g = (**only).clone();
        }
        // A tile named twice: the frontmost one counts.
        out.retain(|(j, ..)| *j != i);
        out.push((i, g, frame));
    }
    out
}

/// `brush.replaceArt`: the selected art (or `ids`/`id`; several objects become one group, as in
/// `brush.new`) becomes the art of scatter, art or pattern brush `name`, keeping its other options,
/// as one undo step. A pattern brush takes the tiles `brush.placeArt` places by their names
/// ([`tiles_of`]) and other art as its side tile. When strokes use the brush and `applyToStrokes` is
/// false, the brush and its strokes stay as they were and a copy of the brush with the new art is
/// added after it and becomes the current brush; otherwise the strokes redraw with the new art.
pub(super) fn brush_replace_art(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.replaceArt";
    let name = name_param(p, C)?.to_string();
    let apply = super::switch_or(p, "applyToStrokes", true, C)?;
    let mut lib = brush::library(&s.doc()?.doc);
    let i = lib.iter().position(|b| b.name == name).ok_or_else(|| bad(C, format!("no brush named `{name}`")))?;
    if lib[i].art().is_empty() {
        return Err(bad(C, no_art(&name)));
    }
    let art = selection_art(s, p, C)?.ok_or_else(|| bad(C, "nothing selected"))?;
    let d = &s.doc()?.doc;
    let symbols = d.symbol_boxes();
    let check = |n: &Node| if has_width(n, &symbols) { Ok(()) } else { Err(bad(C, "the selected art has no width")) };
    let mut b = lib[i].clone();
    // The fields of the stored brush whose art is replaced.
    let mut new_art = vec![];
    match &mut b.kind {
        BrushKind::Scatter(sc) => {
            check(&art)?;
            sc.art = art;
            new_art.push(brush::ART_FIELD);
        }
        BrushKind::Art(a) => {
            check(&art)?;
            a.art = art;
            new_art.push(brush::ART_FIELD);
        }
        BrushKind::Pattern(pb) => {
            for (t, art, frame) in tiles_of(art) {
                check(&art)?;
                set_tile(pb, t, art, frame);
                new_art.push(brush::TILE_FIELDS[t]);
            }
        }
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => return Err(bad(C, no_art(&name))),
    }
    let used = !brush_unused_in(d, &lib).contains(&name);
    if apply || !used {
        let was = std::mem::replace(&mut lib[i], b);
        save_brush_art(s, "Replace Brush Art", lib, (i, Some((&was, new_art.as_slice()))), &[])?;
        return Ok(json!({ "name": name }));
    }
    b.name = brush::unique_name(d, &lib, &format!("{} copy", name.trim()));
    let copy = b.name.clone();
    s.edit("Replace Brush Art", |d, _| {
        own_symbol_sets(d, &mut b, None);
        lib.insert(i + 1, b);
        d.unknown.insert(brush::CURRENT_KEY.into(), json!(copy));
        brush::store_from(d, &lib, &[brush::MadeFrom { stored: &name, name: &copy, new_art: &new_art }]);
        Ok(())
    })?;
    Ok(json!({ "name": copy }))
}

fn active_brushed_row(item: &AppearanceItem) -> bool {
    vectorcraft_render::effects::paints(item) && matches!(item, AppearanceItem::Stroke(st) if st.brush.is_some())
}

/// Paint rows run from back to front. One editable base can sit on either side of the brush art,
/// but cannot preserve a stack that alternates between brushed and other paint more than once.
fn compound_brush_below_paint(n: &Node) -> Result<bool> {
    let mut rows = n.appearance.items.iter().filter(|item| vectorcraft_render::effects::draws(item));
    let Some(first) = rows.next() else { return Ok(false) };
    let first_brushed = active_brushed_row(first);
    let mut previous = first_brushed;
    let mut changes = 0;
    for item in rows {
        let brushed = active_brushed_row(item);
        if brushed != previous {
            changes += 1;
            previous = brushed;
        }
        if changes > 1 {
            return Err(EngineError::Other(
                "the compound shape's brush art interleaves with other paint; preserving paint order would require splitting the editable compound shape".into(),
            ));
        }
    }
    Ok(first_brushed && changes == 1)
}

/// `n`, a compound shape's evaluated art, whose paths each paint one fill or stroke, with each
/// brushed path in it, at any depth, replaced by its brush art. Paths whose fill or stroke is hidden
/// stay, hidden ([`keeps_hidden_row`]); the other paths that draw nothing are left out. A path whose
/// fill or stroke has a random Transform effect becomes the art it draws ([`random_row_art`]).
fn expand_brushes_within(d: &Document, n: &Node) -> Result<Node> {
    if brush::has_brush(n)
        && let Some(g) = brush::expand(d, n)
    {
        return Ok(g);
    }
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return random_row_art(d, n);
    }
    let mut out = n.clone();
    if let NodeKind::Group { children, .. } = &mut out.kind {
        children.retain(|c| {
            !matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                || c.appearance.items.iter().any(|item| vectorcraft_render::effects::draws(item) || keeps_hidden_row(item))
        });
        for c in children {
            *c = Arc::new(expand_brushes_within(d, c)?);
        }
    }
    Ok(out)
}

/// `n`, a path with one fill or stroke, as the art it draws when that row draws with a Transform
/// effect with Random on: the object's id seeds Random, and each expanded path gets an id of its
/// own. An error when the row's effects cannot be applied in full. Any other path stays as it is, a
/// hidden row's included.
fn random_row_art(d: &Document, n: &Node) -> Result<Node> {
    use crate::cmd::expand;
    use vectorcraft_render::effects;

    if !n.appearance.items.iter().any(effects::draws) || !expand::has_seeded(n) {
        return Ok(n.clone());
    }
    effects::try_whole_effects(|| expand::bake_seeded(d, n)).ok().flatten().ok_or_else(|| {
        EngineError::Other(
            "a fill or stroke of the compound shape has a random Transform effect that cannot be expanded in full; turn off its Random first".into(),
        )
    })
}

/// Is `item` a hidden fill or stroke without a brush that paints when it is shown? Expanding the
/// brush strokes keeps such a row, hidden.
fn keeps_hidden_row(item: &AppearanceItem) -> bool {
    !item.visible() && vectorcraft_render::effects::paints_when_shown(item) && !matches!(item, AppearanceItem::Stroke(st) if st.brush.is_some())
}

/// `evaluated`, the evaluated art of the compound shape `n` whose copies carry its raster effects,
/// every effect applied in full, with its hidden fills and strokes as hidden paths in each copy
/// ([`with_hidden_paths`]). An error when the paths of the hidden rows keep effects from being
/// applied in full, or leave room for fewer copies.
fn with_hidden_rows(d: &Document, n: &Node, evaluated: &Node) -> Result<Node> {
    use vectorcraft_render::effects;

    if !n.appearance.items.iter().any(keeps_hidden_row) {
        return Ok(evaluated.clone());
    }
    let evaluate = || effects::evaluate_container_rows(Some(d), n, |item| effects::draws(item) || keeps_hidden_row(item));
    effects::try_whole_effects(evaluate).ok().flatten().and_then(|all| with_hidden_paths(evaluated, &all)).ok_or_else(|| {
        EngineError::Other(
            "the compound shape's effects cannot be applied in full with its hidden fills and strokes; delete its hidden rows first".into(),
        )
    })
}

/// `drawn` with the hidden paths of `all`, the same art evaluated with its hidden rows, at their
/// place in the paint order. The rest stays as `drawn` has it: a hidden path can widen the bounds
/// that an effect measures. `None` when the two are not built alike apart from the hidden paths.
fn with_hidden_paths(drawn: &Node, all: &Node) -> Option<Node> {
    /// Is `n` a hidden row's path, or the group of its paths?
    fn hidden(n: &Node) -> bool {
        match &n.kind {
            NodeKind::Group { children, .. } => !children.is_empty() && children.iter().all(|c| hidden(c)),
            _ => n.appearance.items.iter().any(keeps_hidden_row),
        }
    }
    let (members, others) = match (&drawn.kind, &all.kind) {
        (NodeKind::Group { children, .. }, NodeKind::Group { children: others, .. }) => (children, others),
        (NodeKind::Group { .. }, _) | (_, NodeKind::Group { .. }) => return None,
        _ => return Some(drawn.clone()),
    };
    let mut members = members.iter();
    let mut merged = vec![];
    for other in others {
        merged.push(if hidden(other) { other.clone() } else { Arc::new(with_hidden_paths(members.next()?, other)?) });
    }
    if members.next().is_some() {
        return None;
    }
    let mut out = drawn.clone();
    if let Some(children) = out.children_mut() {
        *children = merged;
    }
    Some(out)
}

/// Does a brushed stroke of `n`, or of a path at any depth in it, draw any brush art? One whose brush
/// places no art along the path, or only art that paints nothing, does not, and neither does one at an
/// opacity of 0, which the group of its paths has when the stroke paints several.
fn brush_draws(d: &Document, n: &Node) -> bool {
    n.opacity > 0.0 && (own_brush_draws(d, n) || n.children().into_iter().flatten().any(|c| brush_draws(d, c)))
}

/// [`brush_draws`] for the brushed strokes of `n` itself, whatever the opacity of `n`.
fn own_brush_draws(d: &Document, n: &Node) -> bool {
    brush::has_brush(n) && brush::node_pieces(d, n).is_some_and(|pieces| super::super::object::brush_pieces_can_draw(d, &pieces))
}

/// The art `evaluate` makes as the canvas draws it, and whether every geometry effect in it was
/// applied in full ([`vectorcraft_render::effects::try_whole_effects`]). An attempt that was not takes
/// nothing from the budgets of the art made after it.
fn drawn_and_whole<T>(evaluate: impl Fn() -> T) -> (T, bool) {
    match vectorcraft_doc::live::undoing_failed_work(|| vectorcraft_render::effects::try_whole_effects(&evaluate)) {
        Ok(art) => (art, true),
        Err(_) => (evaluate(), false),
    }
}

/// Compound shape `n` as a group that holds its brush art, `None` when it has no brushed stroke. An
/// error when the brush art would be made without a geometry effect that could not be applied in
/// full, such as one whose live-effect plug-in is missing. A brush that draws nothing makes no such
/// art.
fn expand_compound_brush(d: &Document, n: &Node) -> Result<Option<Node>> {
    use vectorcraft_render::effects;

    let incomplete = || {
        EngineError::Other(
            "a geometry effect on the compound shape or its members could not be applied in full; turn it off or make fewer copies first".into(),
        )
    };
    let brush_below = compound_brush_below_paint(n)?;
    // Check the area budget before asking the renderer to evaluate the shape.
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    let (area, area_whole) = drawn_and_whole(|| effects::compound_shape_art(Some(d), n, Some(&hook)));
    let mut area = area.ok_or_else(|| EngineError::Other("the compound shape is too complex to expand".into()))?;
    let has_effects = !n.appearance.effects.is_empty();
    // With effects, the evaluated paths supply the artwork and this area supplies only the
    // brush names. Without effects, skip zero-width strokes as the compound renderer does.
    for item in &mut area.appearance.items {
        if let AppearanceItem::Stroke(st) = item
            && st.brush.is_some()
            && (has_effects || st.width <= 0.0)
        {
            st.visible = false;
        }
    }
    let composite = |mut group: Node| {
        // Object transparency belongs to the whole replacement, once, including its brush art.
        super::super::object::copy_transparency(&mut group, n);
        if let Some(base) = group.children_mut().and_then(|children| children.first_mut()).filter(|base| base.is_compound_shape()) {
            let base = Arc::make_mut(base);
            super::super::object::copy_transparency(base, &Node::group(NodeId(0), vec![]));
            // The replacement takes the text wrap options too.
            base.extras_mut().wrap = None;
        }
        // Clear the base's transparency and transfer effects while it is still first, then put
        // the whole editable base above brush art that originally painted below its rows.
        if brush_below
            && let Some(children) = group.children_mut()
            && children.first().is_some_and(|base| base.is_compound_shape())
        {
            children.rotate_left(1);
        }
        group
    };
    if !has_effects {
        // The replacement takes the shape's opacity, so the art of a shape at 0% opacity counts too.
        if !area_whole && own_brush_draws(d, &area) {
            return Err(incomplete());
        }
        return Ok(brush::expand_along(d, n, [&area]).map(composite));
    }

    // The effect stack reshapes the member area before the brush is painted. Generate the brush
    // outline from the evaluated stroke paths and leave the shape's own fill and geometry editable.
    let (marked, whole) = drawn_and_whole(|| effects::evaluate_container(Some(d), n));
    let marked = marked.ok_or_else(|| EngineError::Other("the compound shape could not be evaluated".into()))?;
    // The crop marks that copies carry are no part of the area the brush paints around.
    let evaluated = effects::without_carried_marks(&marked);
    let paths = evaluated.children().into_iter().flatten();
    // Does each copy of the shape's Transform effect carry the raster effects listed before it, or
    // those of the shape's own fills and strokes?
    let carried = effects::copies_carry_raster(n);
    // A brush that draws nothing on any of the paths is a silent one, as on a stroke without a paint.
    let nested_brush =
        paths.clone().filter(|path| path.opacity > 0.0).flat_map(|path| path.children().into_iter().flatten()).any(|c| brush_draws(d, c));
    if nested_brush && !carried {
        return Err(EngineError::Other("turn off the effect that groups the compound shape's brush art before expanding it".into()));
    }
    if !whole && (nested_brush || paths.clone().any(|path| brush_draws(d, path))) {
        return Err(incomplete());
    }
    // Such copies cannot share one editable base: each stays a group with its effects, holding its
    // paths, the hidden ones included, their brush art and its crop marks. The groups replace the shape
    // and its Transform effect, so art with fewer copies or without a later effect, refused above, does
    // not take its place.
    if nested_brush {
        let copies = with_hidden_rows(d, n, &marked)?;
        let copies = copies.children().into_iter().flatten().map(|c| expand_brushes_within(d, c).map(Arc::new)).collect::<Result<_>>()?;
        let mut group = Node::group(NodeId(0), copies);
        group.visible = n.visible;
        group.name = n.name.clone();
        group.appearance.effects = evaluated.appearance.effects.clone();
        super::super::object::copy_transparency(&mut group, n);
        group.extras_mut().graph_design_art = n.extras().graph_design_art;
        return Ok(Some(group));
    }
    // Keep the omitted rows in the library lookup so a recognized silent brush can still be removed.
    let Some(mut group) = brush::expand_along(d, n, paths.map(AsRef::as_ref).chain(std::iter::once(&area))) else { return Ok(None) };
    // The brush drew nothing: the editable base keeps every effect, so its copies still carry theirs.
    if carried {
        return Ok(Some(composite(group)));
    }
    if let Some(base) = group.children_mut().and_then(|children| children.first_mut()).filter(|base| base.is_compound_shape()) {
        let base = Arc::make_mut(base);
        // Its raster effects go to the replacement below; its Transform effects stay in their places.
        effects::pin_transforms(base);
        base.appearance.effects.retain(|effect| effects::is_geometry(&effect.id) || effects::is_pathfinder(&effect.id));
    }
    // The effects left by evaluation act on the composite, so they follow the whole replacement.
    group.appearance.effects = evaluated.appearance.effects.clone();
    Ok(Some(composite(group)))
}

pub(super) fn expand_brush(s: &mut Session, p: &Value) -> Result<Value> {
    super::super::pathops::with_trim_param(s, p, "object.expandBrush", |s| expand_brush_art(s, p))
}

/// Replace the target brush strokes with their brush art.
fn expand_brush_art(s: &mut Session, p: &Value) -> Result<Value> {
    let mut checked = roots(s, p)?;
    let ids = brush_targets(&s.doc()?.doc, &checked);
    let ids: Vec<NodeId> = ids.into_iter().filter(|id| s.doc().ok().and_then(|st| st.doc.node(*id)).is_some_and(brush::has_brush)).collect();
    if ids.is_empty() {
        return Err(EngineError::Other("Expand: no brush strokes selected".into()));
    }
    let d = &s.doc()?.doc;
    if crate::cmd::named_ids(p)?.is_some() {
        // A named object of a compound that expands is checked itself, along with the compound.
        let expanding: BTreeSet<NodeId> = ids.iter().copied().collect();
        checked.retain(|id| d.node(*id).is_some_and(|n| expanding.contains(&appearance_owner(d, n).id)));
        checked.extend(&ids);
        crate::cmd::edit::check_editable(d, &checked, "object.expandBrush")?;
    }
    // A compound keeps one editable base, and its brush pieces do not evaluate stroke-row effects.
    // Check every target before editing, even when a preceding target could expand successfully.
    let lib = brush::library(d);
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        for item in &n.appearance.items {
            if let AppearanceItem::Stroke(st) = item
                && let Some(name) = &st.brush
                && !lib.iter().any(|b| b.name == *name)
            {
                return Err(EngineError::Other(format!("Expand: no brush named `{name}`")));
            }
        }
    }
    for n in ids.iter().filter_map(|id| d.node(*id)).filter(|n| n.is_compound_shape()) {
        compound_brush_below_paint(n)?;
        if n.appearance
            .items
            .iter()
            .any(|item| active_brushed_row(item) && matches!(item, AppearanceItem::Stroke(st) if st.effects.iter().any(|effect| effect.visible)))
        {
            return Err(EngineError::Other(
                "the compound shape's brushed stroke has visible Appearance effects; turn them off or use Expand Appearance first".into(),
            ));
        }
    }
    let (out, wrap_dropped) = with_dropped(|| {
        s.edit("Expand", |d, sel| {
            let before = d.clone();
            let out = d.keep_envelope_sources(&ids, |d| replace_with_brush_art(d, &ids))?;
            fit_made_wraps(&before, d, out.iter().copied())?;
            sel.set(out.iter().copied());
            Ok(out)
        })
    })?;
    let mut reply = json!({ "ids": ids_json(&out) });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Replaces each brushed object with a group of its expanded art and returns the group IDs.
/// The group keeps the text wrap options when its pieces can wrap type as the original object did.
/// Otherwise, the replacement loses its options and the command warns.
fn replace_with_brush_art(d: &mut Document, ids: &[NodeId]) -> Result<Vec<NodeId>> {
    let mut out = vec![];
    for id in ids {
        let Some(n) = d.node(*id).cloned() else { continue };
        let expanded = if n.is_compound_shape() { expand_compound_brush(d, &n)? } else { brush::expand(d, &n) };
        let Some(g) = expanded else { continue };
        let mut g = brush::reid_drawn(d, g);
        let (par, idx, _) = d.position(*id).ok_or(EngineError::NoNode(*id))?;
        crate::cmd::object::mark_replacement(d, &[*id], &mut g);
        if let Some(wrap) = n.extras().wrap
            && !pieces_keep(wrap, g.children().map(Vec::as_slice).unwrap_or_default(), wrap_outline_units(&n))
        {
            set_wrap_alone(&mut g, None);
            note_dropped(true);
        } else {
            note_dropped(g.take_text_wrap(&n));
        }
        let gid = g.id;
        d.remove(*id)?;
        d.insert(par, idx, g)?;
        out.push(gid);
    }
    Ok(out)
}

/// Paints a `path.freehand` stroke with the brush `brush` names, in one undo step with the path.
/// A `brush` left out draws the plain path; a `brush` that is not a string (null included) or names no
/// brush in the document, a `style` other than "pencil" or "brush", and a `brush` for a path with
/// no stroke are errors before anything is drawn.
pub(super) fn brush_freehand(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "brush.freehand";
    let name = match crate::cmd::text_param(p, "brush", C)? {
        None => None,
        Some(n) if brush::find(&s.doc()?.doc, n).is_some() => Some(n.to_string()),
        Some(n) => return Err(bad(C, format!("no brush named `{n}`"))),
    };
    match p.get("style") {
        None | Some(Value::Null) => {}
        Some(v) if matches!(v.as_str(), Some("pencil" | "brush")) => {}
        Some(v) => return Err(bad(C, format!("`style` must be \"pencil\" or \"brush\", not {v}"))),
    }
    let spec = find_command("path.freehand").ok_or_else(|| EngineError::UnknownCommand("path.freehand".into()))?;
    let checked = crate::schemas::check(spec, p, s.replaying())?;
    crate::cmd::draw2::freehand_brushed(s, checked.as_ref().unwrap_or(p), name.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::Appearance;

    /// Hidden paths join the visible art they were evaluated with, which keeps its own geometry, and
    /// join no art that is built another way.
    #[test]
    fn hidden_paths_join_only_art_built_alike() {
        let square = |width: f64, visible: bool| {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            fill.visible = visible;
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, width, 10.0));
            Arc::new(Node::path(NodeId(1), path, Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }))
        };
        let drawn = Node::group(NodeId(2), vec![square(10.0, true)]);
        for width in [10.0, 20.0] {
            let all = Node::group(NodeId(2), vec![square(width, false), square(width, true)]);
            let want = Node::group(NodeId(2), vec![square(width, false), square(10.0, true)]);
            assert_eq!(with_hidden_paths(&drawn, &all), Some(want), "{width}");
        }
        let fewer = Node::group(NodeId(2), vec![square(10.0, false)]);
        let more = Node::group(NodeId(2), vec![square(10.0, false), square(10.0, true), square(10.0, true)]);
        for all in [fewer, more, (*square(10.0, true)).clone()] {
            assert_eq!(with_hidden_paths(&drawn, &all), None);
        }
    }
}
