//! Dynamic symbols (Symbol Options › Symbol Type): an instance of a dynamic symbol changes the
//! appearance of objects in the symbol's art and stays linked to the symbol
//! (`symbol.instance.setAppearance`, `symbol.instance.reset`). The changes live on the instance
//! ([`vectorcraft_doc::symbol_overrides`]); editing the symbol keeps those whose object is still
//! there and draws them ([`fit_overrides`]).

use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_color::BlendMode;
use vectorcraft_doc::VariantLookup;
use vectorcraft_doc::symbol_overrides::{self, SymbolOverride};

use super::{Document, EngineError, Node, NodeId, NodeKind, Result, Session, Value, bad, check_numbers, ids_json, json, roots, selected_instances};
use crate::cmd::gradient::{check_run_pattern, place_run_paint};

/// The `type` param, Symbol Options › Symbol Type: `Some(true)` for dynamic.
pub(super) fn type_param(p: &Value, cmd: &str) -> Result<Option<bool>> {
    let Some(v) = crate::cmd::given(p, "type") else { return Ok(None) };
    match v.as_str() {
        Some("static") => Ok(Some(false)),
        Some("dynamic") => Ok(Some(true)),
        _ => Err(bad(cmd, format!("type must be static or dynamic, not {v}"))),
    }
}

/// The `type` a symbol reports.
pub(super) fn type_id(dynamic: bool) -> &'static str {
    if dynamic { "dynamic" } else { "static" }
}

/// Fit the appearance changes of instances `ids` to their symbols: an instance of a static (or
/// missing) symbol keeps none, an instance of a dynamic one those its art still draws ([`fit_parts`]).
pub(super) fn fit_overrides(d: &mut Document, ids: &[NodeId]) {
    let symbols = VariantLookup::default();
    for id in ids {
        let art = match d.node(*id) {
            Some(n) if !n.extras().symbol_overrides.is_empty() => match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => symbols.symbol(d, symbol).filter(|s| s.dynamic).map(|s| s.art.clone()),
                _ => continue,
            },
            _ => continue,
        };
        let Some(n) = d.node_mut(*id) else { continue };
        let mut e = n.extras_mut();
        match art {
            Some(art) => fit_parts(&mut e.symbol_overrides, &art),
            None => e.symbol_overrides.clear(),
        }
    }
}

/// The instance `id` names (else the one selected object) and its symbol's art; the symbol must
/// be dynamic.
fn dynamic_instance(s: &Session, p: &Value, cmd: &str) -> Result<(NodeId, Arc<Node>)> {
    let d = &s.doc()?.doc;
    let not_one = || bad(cmd, "select a symbol instance");
    let [id] = roots(s, p)?[..] else { return Err(not_one()) };
    let Some(NodeKind::SymbolInstance { symbol, .. }) = d.node(id).map(|n| &n.kind) else { return Err(not_one()) };
    let sym = d.symbols.iter().find(|x| x.name == *symbol).ok_or_else(|| bad(cmd, format!("no symbol named `{n}`", n = symbol)))?;
    refuse_static(sym, cmd)?;
    Ok((id, sym.art.clone()))
}

/// Refuse `sym` when it is a static symbol: its instances take no changes of their own.
pub(super) fn refuse_static(sym: &vectorcraft_doc::Symbol, cmd: &str) -> Result<()> {
    if sym.dynamic {
        return Ok(());
    }
    let name = &sym.name;
    Err(bad(cmd, format!("`{name}` is a static symbol: set its Symbol Type to Dynamic first")))
}

/// The selected object of a dynamic symbol instance's art (Direct Selection): the instance and the
/// object's path in the symbol's art.
pub(crate) fn selected_part(s: &Session) -> Result<Option<(NodeId, Vec<u32>)>> {
    Ok(s.doc()?.selection.symbol_part.as_ref().map(|sp| (sp.instance, sp.path.clone())))
}

/// [`selected_part`] for the commands that change its fill and stroke: refused for a nested symbol
/// instance, which takes neither ([`symbol_overrides::takes_part_paint`]).
pub(crate) fn selected_paint_part(s: &Session) -> Result<Option<(NodeId, Vec<u32>)>> {
    let st = s.doc()?;
    if super::variants::picked_nested_symbol(&st.doc, &st.selection).is_some() {
        return Err(part_only());
    }
    selected_part(s)
}

/// Change instance `id`'s own appearance for the object at `path` of its art by `f`, as one undo
/// step named `label`; nothing is recorded when the change leaves it as it was. Replies how many
/// objects the instance changes. A tint of the object ([`SymbolOverride::tint`]) stays under it.
pub(crate) fn edit_part(s: &mut Session, id: NodeId, path: &[u32], label: &str, f: impl FnOnce(&mut SymbolOverride)) -> Result<usize> {
    edit_part_and_tint(s, id, path, label, false, f)
}

/// The change `list` holds for the object at `path`, a tint left out; an empty one when it has none.
fn own_change(list: &[SymbolOverride], path: &[u32]) -> SymbolOverride {
    let own = list.iter().find(|o| o.path == path && o.tint.is_none());
    own.cloned().unwrap_or_else(|| SymbolOverride { path: path.to_vec(), ..Default::default() })
}

/// How many objects the changes `list` name: a tint and the object's own change name one.
fn objects_changed(list: &[SymbolOverride]) -> usize {
    list.iter().map(|o| o.path.as_slice()).collect::<HashSet<_>>().len()
}

/// Take out of `list` what keeps an object out of the tint around it
/// ([`SymbolOverride::keeps_tint_out`]) when no object around it has a tint above 0.
fn drop_unused_exclusions(list: &mut Vec<SymbolOverride>) {
    let tinted: HashSet<Vec<u32>> = list.iter().filter(|o| o.tint.is_some_and(|amount| amount > 0.0)).map(|o| o.path.clone()).collect();
    list.retain(|o| !o.keeps_tint_out() || (0..o.path.len()).filter_map(|depth| o.path.get(..depth)).any(|outer| tinted.contains(outer)));
}

/// [`edit_part`], which also takes the object's tint back when `untint` is true, with the tints that
/// instances inside it took from it when they were expanded. A tint that came from a fill of the inner
/// instance's own stays, and so do the tints taken from that one. What keeps an object out of the tint
/// around it ([`SymbolOverride::keeps_tint_out`]) stays too, while there is such a tint.
fn edit_part_and_tint(s: &mut Session, id: NodeId, path: &[u32], label: &str, untint: bool, f: impl FnOnce(&mut SymbolOverride)) -> Result<usize> {
    let list = s.doc()?.doc.node(id).ok_or(EngineError::NoNode(id))?.extras().symbol_overrides.clone();
    let old = own_change(&list, path);
    let mut new = old.clone();
    f(&mut new);
    let taken = untint && list.iter().any(|o| o.path == path && o.tint.is_some() && !o.keeps_tint_out());
    if new == old && !taken {
        return Ok(objects_changed(&list));
    }
    let inside = |inner: &[u32], outer: &[u32]| inner.len() > outer.len() && inner.starts_with(outer);
    let own_tints: HashSet<&[u32]> = list.iter().filter(|o| o.tint.is_some() && !o.tint_inherited).map(|o| o.path.as_slice()).collect();
    let goes = |o: &SymbolOverride| {
        if o.keeps_tint_out() {
            return false;
        }
        if o.path == path {
            return o.tint.is_none() || taken;
        }
        let mut between = (path.len() + 1..o.path.len()).filter_map(|depth| o.path.get(..depth));
        taken && o.tint_inherited && inside(&o.path, path) && !between.any(|outer| own_tints.contains(outer))
    };
    s.edit(label, |d, _| {
        let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
        let mut e = n.extras_mut();
        let list = &mut e.symbol_overrides;
        list.retain(|o| !goes(o));
        if taken {
            drop_unused_exclusions(list);
        }
        if !new.is_empty() {
            list.push(new);
        }
        Ok(objects_changed(list))
    })
}

/// The refusal of a change that is not the fill, stroke, opacity or blend of a path, compound path
/// or type while an object of a symbol instance's art is selected ([`selected_part`]), and of
/// selecting an object of the art that is neither one of those nor a nested symbol instance.
pub(crate) fn part_only() -> EngineError {
    EngineError::Other("Only the fill, stroke, opacity and blend of a path, compound path or type selected in a symbol instance can change".into())
}

pub(super) fn symbol_instance_select_part(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.instance.selectPart";
    if p.get("id").is_none() {
        return Err(bad(C, "missing id"));
    }
    let (id, art) = dynamic_instance(s, p, C)?;
    let path = path_param(p, &art, C)?;
    // Direct Selection passes over hidden, locked and template objects, and over everything in a
    // group or layer that is: the instance in the document, and the object in the symbol's art.
    // A hidden root of the art is drawn, so its objects can be picked.
    if !s.doc()?.doc.is_editable(id) || !symbol_overrides::reachable_part(&art, &path) {
        return Err(bad(C, "the object is hidden or locked"));
    }
    if !symbol_overrides::part(&art, &path).is_some_and(symbol_overrides::selectable_part) {
        // Playback skips a recorded part that can no longer be selected; a live pick gets the status message.
        return Err(if s.restoring_selection { bad(C, part_only().to_string()) } else { part_only() });
    }
    let shown = json!(path);
    s.select(|_, sel| sel.set_symbol_part(id, path))?;
    Ok(json!({ "id": id.0, "path": shown }))
}

/// The `path` param: child indices from the art's root, naming an object of `art`.
pub(super) fn path_param(p: &Value, art: &Node, cmd: &str) -> Result<Vec<u32>> {
    let path: Option<Vec<u32>> =
        p.get("path").and_then(Value::as_array).and_then(|a| a.iter().map(|i| i.as_u64().and_then(|i| u32::try_from(i).ok())).collect());
    let path = path.ok_or_else(|| bad(cmd, "path must be a list of child indices"))?;
    if symbol_overrides::part(art, &path).is_none() {
        let shown = json!(path);
        return Err(bad(cmd, format!("no object at path {shown} in the symbol's art")));
    }
    Ok(path)
}

/// The refusal of `key` (`fill` or `stroke`) for `n`, an object of a dynamic symbol's art, when `n`
/// does not draw that paint of its own; `None` when it does. Paths (not guides),
/// compound paths, type, groups and layers draw them; a symbol instance draws its fill as a stain
/// on its art ([`solid_fill_check`]) and no stroke; an image draws one only when that fill or
/// stroke has a Convert to Shape or Outline Object effect.
fn paint_refusal(n: &Node, key: &str, cmd: &str) -> Option<EngineError> {
    Some(match &n.kind {
        NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => bad(cmd, format!("{key} cannot be set on a guide")),
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Group { .. } | NodeKind::Layer { .. } => return None,
        NodeKind::Image(_) => {
            let effects = if key == "fill" { n.appearance.fill().map(|f| &f.effects) } else { n.appearance.stroke().map(|s| &s.effects) };
            if effects.is_some_and(|e| vectorcraft_render::effects::gives_image_shape(e)) {
                return None;
            }
            bad(cmd, format!("{key} cannot be set on an image without a Convert to Shape or Outline Object effect on it"))
        }
        NodeKind::SymbolInstance { .. } if key == "fill" => return None,
        NodeKind::SymbolInstance { .. } => bad(cmd, "stroke cannot be set on a symbol instance"),
        NodeKind::Blend { .. } => bad(cmd, format!("{key} cannot be set on a blend")),
        NodeKind::Envelope { .. } => bad(cmd, format!("{key} cannot be set on an envelope")),
        NodeKind::Mesh(_) => bad(cmd, format!("{key} cannot be set on a gradient mesh")),
        NodeKind::Repeat(_) => bad(cmd, format!("{key} cannot be set on a Repeat")),
        NodeKind::PlacedDocument(_) => bad(cmd, format!("{key} cannot be set on a placed document")),
        NodeKind::Intertwine { .. } => bad(cmd, format!("{key} cannot be set on an Intertwine group")),
    })
}

/// Refuse a `fill` or `stroke` other than null that the object at `path` of `art` does not draw
/// ([`paint_refusal`]); null, which takes a change back, is taken for every object.
fn check_paint_kinds(p: &Value, art: &Node, path: &[u32], cmd: &str) -> Result<()> {
    let Some(n) = symbol_overrides::part(art, path) else { return Ok(()) };
    for key in ["fill", "stroke"] {
        if p.get(key).is_some_and(|v| !v.is_null())
            && let Some(e) = paint_refusal(n, key, cmd)
        {
            return Err(e);
        }
    }
    Ok(())
}

/// Refuse `fill`, the paint `p` asks for the object at `path` of `art`, when that object is a
/// symbol instance and `fill` is a gradient or a pattern: an instance stains its art with a solid
/// fill only, so such a fill draws nothing.
fn solid_fill_check(p: &Value, art: &Node, path: &[u32], fill: Option<&vectorcraft_color::Paint>, cmd: &str) -> Result<()> {
    let asked = p.get("fill").is_some_and(|v| !v.is_null());
    let is_instance = symbol_overrides::part(art, path).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
    if asked && is_instance && fill.is_some_and(|f| !stains(f)) {
        return Err(bad(cmd, "fill on a symbol instance must be a solid color or none"));
    }
    Ok(())
}

/// Can a symbol instance's fill be `f`? An instance stains its art with a solid fill only.
fn stains(f: &vectorcraft_color::Paint) -> bool {
    match f {
        vectorcraft_color::Paint::Gradient(_) => false,
        vectorcraft_color::Paint::Pattern { .. } => false,
        vectorcraft_color::Paint::None | vectorcraft_color::Paint::Solid { .. } => true,
    }
}

/// Keep the appearance changes `overrides` that name an object of `art` (a symbol's new art), each
/// without a fill or stroke that object does not draw ([`paint_refusal`], [`stains`]); a change
/// left with nothing in it is dropped. A tint stays on every kind of object: it colors the paints
/// in it. What kept an object out of a tint that is gone goes too ([`drop_unused_exclusions`]).
pub(crate) fn fit_parts(overrides: &mut Vec<SymbolOverride>, art: &Node) {
    symbol_overrides::retain_parts(overrides, art);
    for o in overrides.iter_mut().filter(|o| o.tint.is_none()) {
        let Some(n) = symbol_overrides::part(art, &o.path) else { continue };
        let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
        if paint_refusal(n, "fill", FIT).is_some() || (instance && o.fill.as_ref().is_some_and(|f| !stains(f))) {
            o.fill = None;
        }
        if paint_refusal(n, "stroke", FIT).is_some() {
            o.stroke = None;
        }
    }
    overrides.retain(|o| !o.is_empty());
    drop_unused_exclusions(overrides);
}

/// The command name [`fit_parts`] gives [`paint_refusal`], whose refusal it does not show.
const FIT: &str = "symbol.update";

/// `paint`, given by the params `p` in the coordinates of a symbol, as the change of `part`, an object
/// of the symbol's art, holds it for its fill or stroke: characters keep a placement in their type's own
/// space ([`place_run_paint`], which [`check_run_pattern`] refuses a pattern for), and every other
/// object keeps it as given.
pub(crate) fn placed_on_part(part: Option<&Node>, paint: vectorcraft_color::Paint, p: &Value, fill: bool) -> Result<vectorcraft_color::Paint> {
    let Some(NodeKind::Text(t)) = part.map(|n| &n.kind) else { return Ok(paint) };
    check_run_pattern(&paint, p, t.xf)?;
    let mut bounds = t.local_bounds();
    if !fill {
        // A painted stroke on characters without a weight gets 1 pt.
        let width = t.runs.first().map(|r| r.style.stroke_width).filter(|w| *w != 0.0).unwrap_or(1.0);
        bounds = vectorcraft_doc::appearance::stroke_paint_bounds(bounds, width);
    }
    Ok(place_run_paint(&paint, p, t.xf, bounds))
}

/// `fill` or `stroke` of `p` for the change of the object `part`: absent leaves it, null clears it, a
/// colour string or an object of `paint.setFill`'s paint params sets it ([`placed_on_part`]).
fn paint_change(s: &Session, p: &Value, part: Option<&Node>, key: &str, cmd: &str) -> Result<Option<Option<vectorcraft_color::Paint>>> {
    let Some(v) = p.get(key) else { return Ok(None) };
    if v.is_null() {
        return Ok(Some(None));
    }
    let v = if v.is_string() { json!({ "color": v }) } else { v.clone() };
    crate::cmd::paint::check_tint(&v, cmd)?;
    let paint = crate::cmd::paint::paint_from(s, &v)?.ok_or_else(|| bad(cmd, "give color, none, swatch, pattern or gradient"))?;
    Ok(Some(Some(placed_on_part(part, paint, &v, key == "fill")?)))
}

/// The change `p` asks of the override `old`, for the object it names in the symbol's art `art`.
fn changed(s: &Session, p: &Value, art: &Node, old: SymbolOverride, cmd: &str) -> Result<SymbolOverride> {
    let part = symbol_overrides::part(art, &old.path);
    let mut o = old;
    if let Some(fill) = paint_change(s, p, part, "fill", cmd)? {
        o.fill = fill;
    }
    if let Some(stroke) = paint_change(s, p, part, "stroke", cmd)? {
        o.stroke = stroke;
    }
    // A null `opacity` takes the override back.
    if let Some(v) = p.get("opacity") {
        if !v.is_null() {
            check_numbers(p, &["opacity"], cmd)?;
        }
        o.opacity = v.as_f64().map(crate::cmd::opacitymask::percent);
    }
    if let Some(v) = p.get("blend") {
        o.blend = match v {
            Value::Null => None,
            b => Some(b.as_str().and_then(BlendMode::parse).ok_or_else(|| bad(cmd, format!("unknown blend mode {b}")))?),
        };
    }
    Ok(o)
}

pub(super) fn symbol_instance_set_appearance(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.instance.setAppearance";
    if !["fill", "stroke", "opacity", "blend"].iter().any(|k| p.get(k).is_some()) {
        return Err(bad(C, "give fill, stroke, opacity and/or blend"));
    }
    let (id, art) = dynamic_instance(s, p, C)?;
    let path = path_param(p, &art, C)?;
    check_paint_kinds(p, &art, &path, C)?;
    let d = &s.doc()?.doc;
    let old = own_change(&d.node(id).ok_or(EngineError::NoNode(id))?.extras().symbol_overrides, &path);
    let new = changed(s, p, &art, old, C)?;
    solid_fill_check(p, &art, &path, new.fill.as_ref(), C)?;
    // A null fill takes a tint back too.
    let untint = p.get("fill").is_some_and(Value::is_null);
    let count = edit_part_and_tint(s, id, &path, "Symbol Instance Appearance", untint, |o| *o = new)?;
    Ok(json!({ "id": id.0, "overrides": count }))
}

pub(super) fn symbol_instance_reset(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = selected_instances(s, p)?;
    if ids.is_empty() {
        return Err(EngineError::Other("no symbol instances selected".into()));
    }
    let d = &s.doc()?.doc;
    let variants = VariantLookup::default();
    let changed: Vec<NodeId> = ids.into_iter().filter(|id| d.node(*id).is_some_and(|n| super::variants::instance_changed(d, &variants, n))).collect();
    if !changed.is_empty() {
        s.edit("Reset Symbol Instance", |d, _| {
            super::variants::reset(d, &changed);
            Ok(())
        })?;
    }
    Ok(json!({ "ids": ids_json(&changed) }))
}
