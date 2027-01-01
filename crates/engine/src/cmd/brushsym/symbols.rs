use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::dynamic::{fit_overrides, type_id, type_param};
use super::symbolism::{Grid, Mean, Method, Sides, look, mean, method_param, natural_side, record_set_density, spacing, spray_modes, wrap_angle};
use super::{
    Affine, AppearanceItem, Arc, CURRENT_SYMBOL, Color, Document, EngineError, FLOWS_BETWEEN_LAYERS, FillLayer, HALF, Node, NodeId, NodeKind, Paint,
    Point, Result, SIZES_KEY, Session, Symbol, SymbolExportType, SymbolNineSlice, SymbolRegistration, Value, Vec2, appearance_owner, bad, brush,
    color_param, ids_json, joined_art, json, name_param, named_ids, number_or, ok, remove_each, roots, selected_roots, separate, set_unknown,
    str_param, switch_or, symbol_art_roots,
};
use crate::cmd::expand::{LEFT_AS_THEY_ARE, before_breaking, report_left_because};
use crate::cmd::object::check_shared_masks;
use crate::cmd::repeater::{WrappedMasks, refresh_stored_inline_wrap, same_stored_wrap_inputs};
use crate::cmd::textwrap_results::{
    append_warning, drop_unjoined_wraps_unless, fit_made_wraps, note_dropped, settle_stored_wraps, warn_dropped, with_dropped,
};
use crate::cmd::{edit::roots_in_paint_order, textwrap::WrapRefreshBudget};
pub(crate) use vectorcraft_doc::SYMBOL_SET;
pub use vectorcraft_doc::is_symbol_set;
use vectorcraft_doc::{ChangedMasks, VariantBases, VariantLookup, live::max_generated, placed_document::art_requests};
use vectorcraft_flatten::own_paint::{PAINTED_OVER, before_stored, before_targets_with_budget, edited_layer_with_overrides};
pub(crate) use vectorcraft_flatten::symbols::{
    InstanceClip, MAX_EXPAND_NODES, sampled_instance_stays_linked, sampling_makes_art, set_natural_size, stored_natural_size,
};
use vectorcraft_flatten::symbols::{
    InstancePlace, expand_in_place, expanded_bound, expanded_instance, gives_drawn_art, needs_live_instance, noting_row_effects_left_out, past_bound,
    take_nested_instance_wrap,
};
use vectorcraft_flatten::wraps::{clip_pieces_join, on_copy, pieces_join, runs_inside, set_wrap_alone, stops_joining};

// ---------- symbols ----------

pub(crate) fn natural_size(d: &Document, name: &str) -> (f64, f64) {
    stored_natural_size(d, name).unwrap_or((2.0 * HALF, 2.0 * HALF))
}

/// Make what shows symbol `from` show symbol `to` (its instances, the inline graphics of type and the
/// graphics mapped onto 3D objects and type paths): in the layers, the art of symbols, patterns, graph
/// designs and brushes, their opacity masks, and graphic styles. With `bases`, the document's before
/// the rename, the areas of Repeater templates keep the art they take by the symbol's name.
pub(super) fn rename_everywhere(d: &mut Document, from: &str, to: &str, bases: Option<&VariantBases>) {
    let patterns = d.patterns.iter_mut().chain(d.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()));
    let trees = d
        .layers
        .iter_mut()
        .chain(d.symbols.iter_mut().map(|sym| &mut sym.art))
        .chain(d.graph_designs.iter_mut().map(|g| &mut g.art))
        .chain(patterns.flat_map(|p| p.art.iter_mut()));
    for art in trees {
        if let Some(renamed) = vectorcraft_render::effects::with_symbol_renamed(art, from, to, bases) {
            *art = Arc::new(renamed);
        }
    }
    let styled =
        |g: &vectorcraft_doc::GraphicStyle| vectorcraft_render::effects::appearance_graphic_symbols(&g.appearance).iter().any(|name| name == from);
    if d.graphic_styles.iter().any(styled) {
        for style in d.graphic_styles.iter_mut() {
            vectorcraft_render::effects::rename_appearance_graphic_symbol(&mut style.appearance, from, to);
        }
    }
    rename_in_brushes(d, from, to, bases);
}

/// Renames symbol `from` to `to` in the art of the stored brushes (the default ones show no
/// symbols). An entry that does not name it, or that does not parse, stays as it was read; a
/// changed one is merged into its entry, which keeps the fields the brush definition does not read.
fn rename_in_brushes(d: &mut Document, from: &str, to: &str, bases: Option<&VariantBases>) {
    let Some(stored) = d.unknown.get_mut(brush::DOC_KEY).and_then(Value::as_array_mut) else { return };
    for raw in stored {
        let Ok(mut b) = brush::Brush::from_json(raw.clone()) else { continue };
        let base = json!(b);
        let mut changed = false;
        for art in b.art_mut() {
            if let Some(renamed) = vectorcraft_render::effects::with_symbol_renamed(art, from, to, bases) {
                *art = renamed;
                changed = true;
            }
        }
        if changed {
            *raw = crate::cmd::swatch::merge_stored(raw.take(), &base, json!(b));
        }
    }
}

/// Instance transform for a symbol of natural size `(w, h)` whose registration point is at `at`.
pub(crate) fn place_xf(at: Point, (w, h): (f64, f64), reg: SymbolRegistration) -> Affine {
    let c = at - reg.offset_from_center(w, h);
    Affine::translate(c.to_vec2()) * Affine::scale_non_uniform(w / (2.0 * HALF), h / (2.0 * HALF))
}

/// Where a placed symbol instance goes in the active document, worked out before the edit from
/// the drawing mode, the selection and the layer new art goes into.
pub(crate) struct Placement {
    parent: Option<NodeId>,
    behind: bool,
    anchor: Option<NodeId>,
}

impl Placement {
    /// On top of the layer new art goes into; in Draw Behind, directly below the bottommost
    /// selected object (beside the compound path that holds it), or at the bottom of that layer
    /// when nothing is selected. An error when that layer is locked or hidden.
    pub(crate) fn of(s: &Session) -> Result<Self> {
        let st = s.doc()?;
        let parent = st.target_parent()?;
        let behind = s.draw_mode == crate::DrawMode::Behind;
        let compound_of = |id: NodeId| st.doc.parent_of(id).filter(|p| st.doc.node(*p).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })));
        let anchor = behind.then(|| st.selection.in_paint_order(&st.doc).first().copied()).flatten().map(|id| compound_of(id).unwrap_or(id));
        Ok(Self { parent, behind, anchor })
    }

    /// Inserts instance `n` where this placement puts it.
    pub(crate) fn insert(&self, d: &mut Document, n: Node) -> Result<NodeId> {
        let (parent, index) = match (self.behind, self.anchor.and_then(|a| d.position(a))) {
            (false, _) => return Ok(d.insert(self.parent, usize::MAX, n)?),
            (true, Some((par, i, _))) => (par, i),
            (true, None) => (self.parent, 0),
        };
        Ok(d.insert(parent, index, n)?)
    }
}

fn registration_param(p: &Value, cmd: &str) -> Result<Option<SymbolRegistration>> {
    match p.get("registration") {
        None => Ok(None),
        Some(v) => v.as_u64().and_then(SymbolRegistration::from_u64).map(Some).ok_or_else(|| bad(cmd, "registration must be 0..8")),
    }
}

fn export_type_param(p: &Value, cmd: &str) -> Result<Option<SymbolExportType>> {
    match crate::cmd::recorded_text(p, "exportType", cmd)? {
        None => Ok(None),
        Some(s) => SymbolExportType::from_id(s).map(Some).ok_or_else(|| bad(cmd, format!("exportType must be movieClip or graphic, not `{s}`"))),
    }
}

/// `nineSlice` (bool) and `nineSliceGuides` ([left, top, right, bottom] fractions of the natural
/// size, below 0 or above 1 for a guide outside the art): `None` leaves the symbol alone,
/// `Some(None)` turns 9-slice off, `Some(Some(g))` turns it on with guides `g` (the symbol's
/// current ones, else a quarter in from each edge, when none are given).
fn nine_slice_param(p: &Value, cmd: &str, current: Option<SymbolNineSlice>) -> Result<Option<Option<SymbolNineSlice>>> {
    let on = match p.get("nineSlice") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_bool().ok_or_else(|| bad(cmd, "nineSlice must be true or false"))?),
    };
    let guides = match p.get("nineSliceGuides") {
        None | Some(Value::Null) => None,
        Some(v) => Some(SymbolNineSlice::from_value(v).ok_or_else(|| {
            bad(cmd, "nineSliceGuides must be [left, top, right, bottom], each -16..16, with left + right < 1 and top + bottom < 1")
        })?),
    };
    Ok(match (on, guides) {
        (Some(false), _) => Some(None),
        (None, None) => None,
        (_, Some(g)) => Some(Some(g)),
        (Some(true), None) => Some(Some(current.unwrap_or_default())),
    })
}

/// `alignToPixelGrid` (Symbol Options › Align to Pixel Grid): `None` when it is not given; any
/// value other than true or false, null included, is an error.
fn pixel_grid_param(p: &Value, cmd: &str) -> Result<Option<bool>> {
    match p.get("alignToPixelGrid") {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or_else(|| bad(cmd, "alignToPixelGrid must be true or false")),
    }
}

fn nine_slice_json(d: &Document, name: &str) -> Value {
    d.symbol_nine_slice(name).map_or(Value::Null, SymbolNineSlice::to_value)
}

fn rename_natural_size(d: &mut Document, from: &str, to: &str) {
    if from == to {
        return;
    }
    let size = d.unknown.get(SIZES_KEY).and_then(|m| m.get(from)).cloned();
    set_natural_size(d, from, None);
    if let Some(v) = size
        && let (Some(w), Some(h)) = (v.get(0).and_then(Value::as_f64), v.get(1).and_then(Value::as_f64))
    {
        set_natural_size(d, to, Some((w, h)));
    }
}

/// Normalise art for a symbol definition: returns (art, natural size, centre in the document).
pub(crate) fn normalize(mut art: Node) -> Result<(Node, (f64, f64), Point)> {
    let b = art.geometric_bounds().ok_or_else(|| EngineError::Other("the art has no bounds".into()))?;
    let (w, h) = (b.width().max(1.0), b.height().max(1.0));
    let c = b.center();
    let n = Affine::scale_non_uniform(2.0 * HALF / w, 2.0 * HALF / h) * Affine::translate(-c.to_vec2());
    art.transform(n, false);
    Ok((art, (w, h), c))
}

/// The symbol instances on the layers.
fn all_instances(d: &Document) -> Vec<NodeId> {
    let mut v = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            v.push(n.id);
        }
    });
    v
}

/// The instances of symbol `name` and of its variants, which the Symbols panel counts as one symbol.
fn family_instances(d: &Document, name: &str) -> Vec<NodeId> {
    let names = d.symbol_family(name);
    let mut v = vec![];
    d.walk(|n| {
        if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol)) {
            v.push(n.id);
        }
    });
    v
}

/// The symbol instances in `nodes` and inside them, each once, in the order a walk of each node in
/// turn first reaches them.
fn instances_in<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Vec<NodeId> {
    let (mut v, mut seen) = (vec![], std::collections::HashSet::new());
    for n in nodes {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::SymbolInstance { .. }) && seen.insert(c.id) {
                v.push(c.id);
            }
        });
    }
    v
}

/// The symbols that the objects of `n` (its opacity masks included) show, pushed onto `out`: as an
/// instance, as an inline graphic of type, or as a graphic of a type path's or their own 3D effect.
pub(crate) fn art_symbols(n: &Node, out: &mut Vec<String>) {
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        match &m.kind {
            NodeKind::SymbolInstance { symbol, .. } => out.push(symbol.clone()),
            NodeKind::Text(t) => {
                out.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|inline| inline.symbol.clone()));
                out.extend(t.type_path_paint.as_deref().into_iter().flat_map(vectorcraft_render::effects::appearance_graphic_symbols));
            }
            _ => {}
        }
        // A graphic on a 3D object draws its symbol's art too, and a piece of a Shaper group that is
        // hidden now takes its look again when it reappears.
        out.extend(vectorcraft_render::effects::graphic_symbols(m));
        let looks = m.extras().shaper.iter().flat_map(|spec| spec.piece_looks());
        out.extend(looks.flat_map(vectorcraft_render::effects::appearance_graphic_symbols));
    });
}

/// `base`, or the first "`base` N" (N from 2), that no symbol has and nothing in the document names.
/// A 3D object keeps the name of a graphic whose symbol was deleted, so a new symbol of that name
/// would be drawn on it.
pub(crate) fn unreferenced_symbol_name(d: &Document, base: &str) -> String {
    let taken = super::variants::placed_symbols(d, d.symbols.iter().map(|symbol| symbol.name.clone()).collect());
    std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base} {i}"))).find(|name| !taken.contains(name)).unwrap_or_default()
}

/// Select All Unused (#4918): the symbols nothing places. Instances in the art (opacity masks
/// included), graph designs, pattern tiles and the tiles that pattern editing's Cancel puts back,
/// and the art of the document's brushes count, and so do the instances in the art of every symbol
/// a counted instance places. A symbol placed only inside an unused symbol is unused too. The base of
/// a placed variant is used ([`super::variants::placed_symbols`]).
pub(super) fn symbol_unused(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({ "names": unused_symbols(&s.doc()?.doc) }))
}

/// Delete the symbols nothing places ([`symbol_unused`]), and the variants nothing places → how many
/// symbols of the Symbols panel went. Only an unused symbol's art can place another, so nothing left
/// in the document places a deleted one.
pub(in crate::cmd) fn delete_unused_symbols(d: &mut Document) -> usize {
    let gone = unused_symbols(d).len();
    let used = super::variants::placed_symbols(d, vec![]);
    let names = d.symbols.iter().map(|sym| sym.name.clone()).filter(|n| !used.contains(n)).collect();
    remove_symbols(d, &names);
    gone
}

/// Take the symbols `names`, and what `d` stores by their names, out of it.
fn remove_symbols(d: &mut Document, names: &HashSet<String>) {
    super::variants::forget_symbols(d, names);
    if d.unknown.get(CURRENT_SYMBOL).and_then(Value::as_str).is_some_and(|current| names.contains(current)) {
        d.unknown.remove(CURRENT_SYMBOL);
    }
}

/// The symbols of `d` that nothing places, in panel order ([`symbol_unused`]).
fn unused_symbols(d: &Document) -> Vec<&str> {
    let used = super::variants::placed_symbols(d, vec![]);
    d.listed_symbols().map(|sym| sym.name.as_str()).filter(|n| !used.contains(*n)).collect()
}

/// `symbol.sortByName`: the symbols in name order, ignoring case; a stable sort, so names that
/// differ only in case keep their order. The current symbol is stored by name first, so a document
/// whose current symbol is its first one keeps that symbol current. Nothing is changed, and no undo
/// step is added, when the symbols are already in order.
pub(super) fn symbol_sort(s: &mut Session, _: &Value) -> Result<Value> {
    let key = |sym: &Symbol| sym.name.to_lowercase();
    let d = &s.doc()?.doc;
    if d.listed_symbols().is_sorted_by_key(key) {
        return ok();
    }
    let current = current_symbol(d);
    s.edit("Sort by Name", |d, _| {
        if let Some(name) = current {
            d.unknown.insert(CURRENT_SYMBOL.into(), json!(name));
        }
        d.symbols.sort_by_cached_key(key);
        Ok(())
    })?;
    ok()
}

/// The Symbols panel's current symbol, as `symbol.list` answers it: the stored current symbol
/// while `d` has a symbol of that name (the base symbol of a stored variant), else the first listed
/// symbol; `None` when `d` has no symbols.
pub fn current_symbol(d: &Document) -> Option<String> {
    d.unknown
        .get(CURRENT_SYMBOL)
        .and_then(Value::as_str)
        .filter(|n| d.symbols.iter().any(|s| s.name == *n))
        .map(|n| d.base_symbol(n))
        .or_else(|| d.listed_symbols().next().map(|s| s.name.as_str()))
        .map(str::to_string)
}

pub(super) fn symbol_list(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let list: Vec<Value> = d
        .listed_symbols()
        .map(|sym| {
            let (w, h) = natural_size(d, &sym.name);
            json!({
                "name": sym.name,
                "instances": family_instances(d, &sym.name).len(),
                "size": [w, h],
                "registration": d.symbol_registration(&sym.name).0,
                "exportType": d.symbol_export_type(&sym.name).id(),
                "nineSlice": nine_slice_json(d, &sym.name),
                "type": type_id(sym.dynamic),
                "alignToPixelGrid": d.symbol_pixel_aligned(&sym.name),
            })
        })
        .collect();
    Ok(json!({ "symbols": list, "current": current_symbol(d) }))
}

/// Store `art` ([`normalize`]d, of natural size `size`) as symbol `name`, which becomes the
/// current symbol.
pub(crate) fn store_symbol(d: &mut Document, art: &Node, name: &str, size: (f64, f64)) {
    let art = d.reid_stored(art);
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    set_natural_size(d, name, Some(size));
    d.unknown.insert(CURRENT_SYMBOL.into(), json!(name));
}

/// Replace the root nodes `ids` with one instance of symbol `name` (already stored) placed by
/// `xf`. Frames of threaded text among them leave their threads with the text they show. Returns
/// the instance's id.
pub(crate) fn instance_in_place(d: &mut Document, ids: &[NodeId], name: &str, xf: Affine) -> Result<NodeId> {
    let threaded = crate::cmd::threads::frames(d);
    let id = replace_with_instance(d, ids, name, xf)?;
    crate::cmd::threads::leave_threads(d, &threaded);
    Ok(id)
}

/// Symbol `name` with `art`, in the symbol's own space, for callers that keep their own copy of
/// the symbols (`document.patch`). The instances keep their transforms. Ruler guides are left out,
/// and the artwork of the Mockups in `art` is laid on their surfaces. Art with a Mockup that can't
/// be laid is an error. A new symbol has its natural size unset, so Place puts its art at 100%.
pub(crate) fn set_symbol(d: &mut Document, name: &str, art: &Node) -> std::result::Result<(), String> {
    if d.symbol_edit.as_ref().is_some_and(|e| e.symbol == name) {
        return Err(format!("symbol `{name}` is being edited"));
    }
    let mut art = Arc::new(d.reid_stored(art));
    Document::drop_ruler_guides(&mut art);
    crate::cmd::mockup::lay_stored(&mut art)?;
    // Art from a client holds type without its layout.
    crate::cmd::typecmd::refresh_bounds_in(d, &mut art);
    match d.symbols.iter_mut().find(|s| s.name == name) {
        Some(symbol) => symbol.art = art,
        None if name.trim().is_empty() => return Err("a symbol needs a name".into()),
        None => d.symbols.push(Symbol { dynamic: false, name: name.into(), art }),
    }
    Ok(())
}

/// Replace the root nodes `ids` with one instance of `name` (art already stored), which has the text
/// wrap options they share ([`crate::cmd::textwrap::share_wrap`]). Returns the id.
/// Fails when a clipping path is among them: an instance has no clipping outline
/// ([`Node::clip_shapes`]), so the clip would hide all of its art or show art it hid.
fn replace_with_instance(d: &mut Document, ids: &[NodeId], name: &str, xf: Affine) -> Result<NodeId> {
    let top = *ids.last().ok_or_else(|| EngineError::Other("nothing selected".into()))?;
    let mut clips = vectorcraft_doc::ClippingPathCache::default();
    if ids.iter().any(|id| d.parent_of(*id).and_then(|parent| clips.get(d, parent)) == Some(*id)) {
        return Err(EngineError::Other("A clipping path cannot be replaced with a symbol instance; keep the original art instead".into()));
    }
    let id = d.alloc_id();
    let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf });
    note_dropped(crate::cmd::textwrap::share_wrap(d, &mut instance, ids));
    if separate(d, ids) {
        return Ok(d.wrap(ids, |_| instance)?);
    }
    d.keep_template_sources(ids, |d| {
        let (par, idx, _) = d.position(top).ok_or(EngineError::NoNode(top))?;
        d.insert(par, idx + 1, instance)?;
        for r in ids {
            d.remove(*r)?;
        }
        Ok(id)
    })
}

/// Refuses to make `what` of a clipping path among `ids`, or of art in one: a symbol instance gives
/// a clip group or clipping layer nothing to clip with.
fn refuse_clipping_path(d: &Document, ids: &[NodeId], cmd: &str, what: &str) -> Result<()> {
    if ids.iter().any(|id| crate::cmd::flatten::in_clipping_path(d, *id)) {
        return Err(bad(cmd, format!("a clipping path can't become {what}: select the clip group, or release its mask")));
    }
    Ok(())
}

/// The objects `ids` as the art of a symbol, each with the text wrap options it takes along from a live
/// object it leaves ([`crate::cmd::textwrap::taken_to`]). An instance goes where the last of them is, or,
/// with `keep_art`, the art is a copy and the objects stay. The symbol gets a copy of an opacity mask for
/// each object that shares it, so too many of them are an error ([`check_shared_masks`]). The second value
/// is whether type in the art can flow around an object that was on another layer ([`joined_art`]).
fn symbol_art(d: &Document, ids: &[NodeId], keep_art: bool) -> Result<(Node, bool)> {
    check_shared_masks(ids.iter().filter_map(|id| d.node(*id)))?;
    let to = ids.last().filter(|_| !keep_art).and_then(|id| d.parent_of(*id));
    let taken = ids.iter().filter_map(|id| crate::cmd::textwrap::taken_to(d, *id, to));
    let (art, flows_between_layers) = joined_art(d, taken.map(std::borrow::Cow::into_owned).collect());
    Ok((art.ok_or_else(|| EngineError::Other("nothing selected".into()))?, flows_between_layers))
}

pub(super) fn symbol_new(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.new";
    // `keepArt` leaves the art as ordinary art instead of replacing it with an instance.
    let keep_art = switch_or(p, "keepArt", false, C)?;
    let ids = symbol_art_roots(s, p, keep_art, C)?;
    if !keep_art {
        refuse_clipping_path(&s.doc()?.doc, &ids, C, "a symbol instance")?;
    }
    let (mut art, flows_between_layers) = symbol_art(&s.doc()?.doc, &ids, keep_art)?;
    crate::cmd::threads::keep_shown_text(&s.doc()?.doc, &mut art);
    let (art, size, c) = normalize(art)?;
    let name = s.doc()?.doc.unique_symbol_name(crate::cmd::trimmed_param(p, "name", C)?.unwrap_or("New Symbol"));
    let reg = registration_param(p, C)?.unwrap_or(SymbolRegistration::CENTER);
    let export = export_type_param(p, C)?.unwrap_or_default();
    let nine = nine_slice_param(p, C, None)?.flatten();
    let dynamic = type_param(p, C)?.unwrap_or(false);
    let pixel = pixel_grid_param(p, C)?.unwrap_or(false);
    let iso = s.doc()?.isolation;
    // Keep the art where it was: the geometric centre stays at `c`, whatever the registration is.
    let place = place_xf(c + reg.offset_from_center(size.0, size.1), size, reg);
    let id = s.edit("New Symbol", |d, sel| {
        store_symbol(d, &art, &name, size);
        if let Some(sym) = d.symbols.iter_mut().find(|x| x.name == name) {
            sym.dynamic = dynamic;
        }
        d.set_symbol_registration(&name, reg);
        d.set_symbol_export_type(&name, export);
        d.set_symbol_nine_slice(&name, nine);
        d.set_symbol_pixel_aligned(&name, pixel);
        if keep_art {
            // The art stays where it is and stays selected, apart from art that is hidden or
            // locked, in a hidden or locked group or layer, or on a locked artboard.
            let locks = d.locked_artboards();
            sel.set(ids.iter().copied().filter(|i| crate::cmd::select::is_selectable(d, iso, &locks, *i)));
            return Ok(None);
        }
        let id = instance_in_place(d, &ids, &name, place)?;
        sel.set([id]);
        Ok(Some(id))
    })?;
    if flows_between_layers {
        s.note_settled_warning(FLOWS_BETWEEN_LAYERS);
    }
    Ok(json!({
        "name": name,
        "id": id.map(|i| i.0),
        "registration": reg.0,
        "exportType": export.id(),
        "nineSlice": nine.map_or(Value::Null, SymbolNineSlice::to_value),
        "type": type_id(dynamic),
        "alignToPixelGrid": pixel,
    }))
}

/// Create a second linked instance, converting ordinary selected art to a static symbol when needed.
pub(super) fn symbol_duplicate_linked(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.duplicateLinked";
    // The objects are taken in paint order, and one in a compound path or compound shape, at any
    // depth, as that compound, which does not draw instances inside it. Layers are left out before
    // the objects on them are looked at.
    let named = named_ids(p)?;
    let explicit = named.is_some();
    let listed = named.map_or_else(|| selected_roots(s), Ok)?;
    let ids = {
        let d = &s.doc()?.doc;
        let objects = listed.iter().filter_map(|id| d.node(*id)).filter(|n| !n.is_layer());
        let editable = explicit.then(|| d.editable());
        let mut owners = Vec::new();
        for node in objects {
            let owner = appearance_owner(d, node);
            if editable.as_ref().is_some_and(|editable| !editable(node.id) || (owner.id != node.id && !editable(owner.id))) {
                return Err(bad(C, "the object is hidden or locked"));
            }
            owners.push(owner.id);
        }
        roots_in_paint_order(d, &owners)
    };
    let offset = Vec2::new(number_or(p, "dx", s.prefs.paste_offset, C)?, number_or(p, "dy", s.prefs.paste_offset, C)?);
    let st = s.doc()?;
    let existing = match ids.as_slice() {
        [id] => st.doc.node(*id).and_then(|node| match &node.kind {
            NodeKind::SymbolInstance { symbol, .. } => Some((*id, st.doc.base_symbol(symbol).to_string())),
            _ => None,
        }),
        _ => None,
    };
    let (name, art, flows_between_layers) = match &existing {
        Some((_, name)) => (name.clone(), None, false),
        None => {
            refuse_clipping_path(&st.doc, &ids, C, "a linked symbol")?;
            let (mut art, flows_between_layers) = symbol_art(&st.doc, &ids, false)?;
            crate::cmd::threads::keep_shown_text(&st.doc, &mut art);
            (st.doc.unique_symbol_name("Linked Artwork"), Some(normalize(art)?), flows_between_layers)
        }
    };
    let (original, id) = s.edit("Duplicate Linked", |d, sel| {
        let original = if let Some((art, size, center)) = art {
            store_symbol(d, &art, &name, size);
            let position = place_xf(center, size, SymbolRegistration::CENTER);
            instance_in_place(d, &ids, &name, position)?
        } else {
            existing.as_ref().map(|(id, _)| *id).ok_or_else(|| bad(C, "nothing selected"))?
        };
        let id = crate::cmd::edit::duplicate_in(d, sel, &[original], Affine::translate(offset))?
            .into_iter()
            .next()
            .ok_or(EngineError::NoNode(original))?;
        Ok((original, id))
    })?;
    if flows_between_layers {
        s.note_settled_warning(FLOWS_BETWEEN_LAYERS);
    }
    Ok(json!({"name": name, "original": original.0, "id": id.0}))
}

pub(super) fn symbol_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.options";
    let name = resolve_symbol(&s.doc()?.doc, p, C)?;
    let export = export_type_param(p, C)?;
    let reg = registration_param(p, C)?;
    let nine = nine_slice_param(p, C, s.doc()?.doc.symbol_nine_slice(&name))?;
    let dynamic = type_param(p, C)?;
    let pixel = pixel_grid_param(p, C)?;
    let new_name = crate::cmd::trimmed_param(p, "newName", C)?.map(str::to_string);
    if new_name.is_none() && export.is_none() && reg.is_none() && nine.is_none() && dynamic.is_none() && pixel.is_none() {
        return Err(bad(C, "pass newName, registration, exportType, nineSlice, type and/or alignToPixelGrid"));
    }
    if let Some(ref n) = new_name
        && n != &name
        && s.doc()?.doc.symbols.iter().any(|x| x.name == *n)
    {
        return Err(bad(C, format!("a symbol named `{n}` already exists")));
    }
    let final_name = new_name.clone().unwrap_or_else(|| name.clone());
    // Values the symbol already has leave the document as it is, and no undo step is added.
    let warning = crate::cmd::colorcmds::edit_if_changed(s, "Symbol Options", |before, d| {
        if let Some(ref n) = new_name
            && n != &name
        {
            let bases = d.variant_bases();
            if let Some(sym) = d.symbols.iter_mut().find(|x| x.name == name) {
                sym.name = n.clone();
            }
            rename_everywhere(d, &name, n, Some(&bases));
            rename_natural_size(d, &name, n);
            d.rename_symbol_registration(&name, n);
            d.rename_symbol_export_type(&name, n);
            d.rename_symbol_nine_slice(&name, n);
            d.rename_symbol_pixel_aligned(&name, n);
            d.rename_in_symbol_variants(&name, n);
            super::variants::rename_variants(d, n);
            if d.unknown.get(CURRENT_SYMBOL).and_then(Value::as_str) == Some(name.as_str()) {
                d.unknown.insert(CURRENT_SYMBOL.into(), json!(n));
            }
            // Symbol editing mode follows the new name, and so does its layer.
            if let Some(e) = d.symbol_edit.as_mut().filter(|e| e.symbol == name) {
                e.symbol = n.clone();
                let layer = e.layer;
                if let Some(l) = d.node_mut(layer) {
                    l.name = Some(n.clone());
                }
            }
        }
        if let Some(r) = reg {
            d.set_symbol_registration(&final_name, r);
        }
        if let Some(kind) = export {
            d.set_symbol_export_type(&final_name, kind);
        }
        if let Some(g) = nine {
            d.set_symbol_nine_slice(&final_name, g);
        }
        let mut wrap = WrapRefreshBudget::new();
        if let Some(dynamic) = dynamic
            && let Some(sym) = d.symbols.iter_mut().find(|x| x.name == final_name)
        {
            // A static symbol's instances drop their own appearance changes and replaced nested symbols.
            sym.dynamic = dynamic;
            super::variants::derive_variants(d, &mut wrap)?;
            fit_all_overrides(d, &final_name)?;
        }
        // Turning it on snaps the art and the instances at actual size when the edit ends
        // (`object::refresh_pixel_aligned`).
        if let Some(on) = pixel {
            d.set_symbol_pixel_aligned(&final_name, on);
        }
        Ok((wrap.warning(), before != &*d))
    })?;
    if let Some(warning) = warning {
        s.note_settled_warning(warning);
    }
    Ok(options_json(&s.doc()?.doc, &final_name))
}

/// What `symbol.options` answers for symbol `name`.
fn options_json(d: &Document, name: &str) -> Value {
    json!({
        "name": name,
        "registration": d.symbol_registration(name).0,
        "exportType": d.symbol_export_type(name).id(),
        "nineSlice": nine_slice_json(d, name),
        "type": type_id(d.symbols.iter().any(|x| x.name == name && x.dynamic)),
        "alignToPixelGrid": d.symbol_pixel_aligned(name),
    })
}

/// The symbol `name` names, else the current symbol. A variant's name stands for its base symbol.
fn resolve_symbol(d: &Document, p: &Value, cmd: &str) -> Result<String> {
    match crate::cmd::recorded_text(p, "name", cmd)? {
        Some(n) if d.symbols.iter().any(|s| s.name == n) => Ok(d.base_symbol(n).to_string()),
        Some(n) => Err(bad(cmd, format!("no symbol named `{n}`"))),
        None => current_symbol(d).ok_or_else(|| EngineError::Other("the document has no symbols".into())),
    }
}

pub(super) fn symbol_place(s: &mut Session, p: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let name = resolve_symbol(d, p, "symbol.place")?;
    let centre = d.artboards.first().map(|a| a.rect.center()).unwrap_or(Point::ZERO);
    let at = Point::new(number_or(p, "x", centre.x, "symbol.place")?, number_or(p, "y", centre.y, "symbol.place")?);
    let size = natural_size(d, &name);
    let reg = d.symbol_registration(&name);
    let spot = match crate::cmd::create::art_parent(s, p, "symbol.place")? {
        Some(parent) => Placement { parent: Some(parent), behind: false, anchor: None },
        None => Placement::of(s)?,
    };
    let id = s.edit("Place Symbol Instance", |d, sel| {
        let id = d.alloc_id();
        spot.insert(d, Node::new(id, NodeKind::SymbolInstance { symbol: name.clone(), xf: place_xf(at, size, reg) }))?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0 }))
}

/// Estimating a colored placement can copy its source. Stop estimating as soon as the request
/// cannot fit, before paying to resolve the paints of the remaining instances.
fn expansion_fits(costs: impl Iterator<Item = u64>) -> bool {
    take_costs(&mut (MAX_EXPAND_NODES as u64), costs).is_ok()
}

/// Takes `costs` out of `left`, the objects a command may still make; an error as soon as they don't
/// fit, which leaves `left` as it was.
fn take_costs(left: &mut u64, mut costs: impl Iterator<Item = u64>) -> Result<()> {
    *left = costs.try_fold(*left, u64::checked_sub).ok_or_else(too_many_pieces)?;
    Ok(())
}

fn too_many_pieces() -> EngineError {
    EngineError::Other("Too many pieces to make at once".into())
}

/// What Break Link and Delete Symbol say when the art drawn for an instance lacks a part of an effect.
const INSTANCE_EFFECT_INCOMPLETE: &str = "a geometry effect of a symbol instance could not be applied in full";
/// What they say when the art drawn for an instance has to show a placed document.
const INSTANCE_DRAWS_PLACED: &str = "a symbol instance in perspective, or with shape effects both on it and on its fill or stroke, shows a placed \
     document: expand the placed document in the symbol first";
/// Their warning when an object in the art goes without effects of the instance ([`noting_row_effects_left_out`]).
const ROW_EFFECTS_LEFT_OUT: &str = "an object that shows a placed document or makes too many objects stays without the effects on the fill and \
     stroke of its symbol instance";

/// The art of instance `inst` of `d`, or of a copy of it at `place` ([`expanded_instance`]). Fails when the art
/// is drawn and takes that of a placed document in the symbol, whose resources `d` can lack, and when a
/// geometry effect in art that is drawn could not be applied in full, which the art would then lose.
fn whole_instance_art(d: &mut Document, inst: &Node, place: InstancePlace) -> Result<Option<Node>> {
    use vectorcraft_render::effects::try_whole_effects;

    let drawn = gives_drawn_art(d, inst, place);
    let requests = art_requests();
    let art = try_whole_effects(|| expanded_instance(d, inst, place));
    if drawn && art_requests() != requests {
        return Err(EngineError::Other(INSTANCE_DRAWS_PLACED.into()));
    }
    art.map_err(|_| EngineError::Other(INSTANCE_EFFECT_INCOMPLETE.into()))
}

/// Replace instances `ids` with their art ([`whole_instance_art`]). A hidden or
/// locked instance's art stays hidden or locked, and the art keeps the instance's text wrap. While a
/// dynamic symbol is edited, the art in it takes the instance's id. Returns each replaced instance's
/// id with its art's id. Fails when the instances together make more than [`MAX_EXPAND_NODES`] objects, when
/// [`whole_instance_art`] does, and when the art of one in an Intertwine group can't be intertwined, naming
/// command `cmd`. An error can leave `d` part way.
fn break_links(d: &mut Document, ids: &[NodeId], cmd: &str) -> Result<Vec<(NodeId, NodeId)>> {
    break_links_within(d, ids, None, &mut (MAX_EXPAND_NODES as u64), cmd)
}

/// The symbols whose instances a command expands in the art of others too, and the copies that it measures.
type Nested<'a> = (&'a [String], &'a mut Settled);

/// Replace instance `id` with its art as [`break_links`] does. Returns the art's id, or `None` when
/// `id` stays as it is. The command expands the instances of `nested` in that art later.
fn break_link(d: &mut Document, id: NodeId, nested: Option<Nested<'_>>) -> Result<Option<NodeId>> {
    let Some(inst) = d.node(id).cloned() else { return Ok(None) };
    let Some(mut art) = whole_instance_art(d, &inst, InstancePlace::default())? else { return Ok(None) };
    let (par, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
    // The changes that the symbol's instances make to this one follow to its art by its id.
    if in_edited_dynamic_art(d, id) {
        art = with_own_look_inside(art, &inst);
        d.take_instance_id(&mut art, id);
    } else {
        // A Transform effect with Random on gives other values to an object with another id.
        let made = std::mem::replace(&mut art.id, id);
        vectorcraft_doc::random_transform::settle_own(&mut art);
        art.id = made;
    }
    take_nested_instance_wrap(&mut art, &inst, |art| {
        let (names, settled) = nested?;
        let convert = settled.converts(d, id);
        settled.of(d, art, names, convert)
    });
    art.visible &= inst.visible;
    art.locked |= inst.locked;
    let made = art.id;
    d.remove(id)?;
    d.insert(par, idx, art)?;
    Ok(Some(made))
}

/// [`break_links`] for a command that may still make `left` objects, which the art made here is
/// taken out of, and that expands the instances of `nested` in that art later.
fn break_links_within(d: &mut Document, ids: &[NodeId], mut nested: Option<Nested<'_>>, left: &mut u64, cmd: &str) -> Result<Vec<(NodeId, NodeId)>> {
    take_costs(left, ids.iter().filter_map(|id| d.node(*id)).map(|n| expanded_bound(d, n)))?;
    let mut out = vec![];
    d.keep_envelope_sources(ids, |d| -> Result<()> {
        for id in ids {
            let nested = nested.as_mut().map(|(names, settled)| (*names, &mut **settled));
            let bound = d.node(*id).and_then(|n| drawn_bound(d, n));
            if let Some(art) = break_link(d, *id, nested)? {
                take_costs(left, d.node(art).into_iter().map(|n| bound.map_or(0, |bound| past_bound(n, bound))))?;
                out.push((*id, art));
            }
        }
        Ok(())
    })?;
    let made: Vec<NodeId> = out.iter().map(|(_, art)| *art).collect();
    crate::cmd::intertwine::check_placed(d, &made, cmd)?;
    Ok(out)
}

/// The estimate for instance `inst` ([`expanded_bound`]) when its art can have more objects than that: type
/// and live objects in the art of one that [`needs_live_instance`] can become the art drawn for them.
fn drawn_bound(d: &Document, inst: &Node) -> Option<u64> {
    needs_live_instance(inst).then(|| expanded_bound(d, inst))
}

/// Object › Expand: the symbol instances under `roots` of `d` ([`instances_outside_envelopes`]) replaced
/// by their art, as Break Link places it, each keeping the instance's id and place. The instances
/// that art holds stay instances. A hidden or locked instance's art stays hidden or locked. When
/// the instances together would make more than [`MAX_EXPAND_NODES`] objects, all of them stay
/// instances, and so do those in `kept`. The text wraps of the art are fitted ([`fit_made_wraps`]).
/// Returns whether any instance was expanded.
pub(crate) fn expand_instances_under(d: &mut Document, roots: &[NodeId], kept: &std::collections::HashSet<NodeId>) -> Result<bool> {
    let mut ids = instances_outside_envelopes(d, roots);
    ids.retain(|id| !kept.contains(id));
    if !instances_fit(d, &ids) {
        return Ok(false);
    }
    let before = d.clone();
    d.keep_envelope_sources(&ids, |d| -> Result<bool> {
        let mut any = false;
        for &id in &ids {
            any |= if in_edited_dynamic_art(d, id) { break_link(d, id, None)?.is_some() } else { expand_in_place(d, id)? };
        }
        if any {
            fit_made_wraps(&before, d, ids.iter().copied())?;
        }
        Ok(any)
    })
}

/// Whether the symbol instances `ids` of `d` together make at most [`MAX_EXPAND_NODES`] objects.
pub(crate) fn instances_fit<'a>(d: &Document, ids: impl IntoIterator<Item = &'a NodeId>) -> bool {
    expansion_fits(ids.into_iter().filter_map(|id| d.node(*id)).map(|n| expanded_bound(d, n)))
}

/// The symbol instances under `roots` of `d` that Object › Expand turns into their art: those
/// without effects (Expand Appearance bakes the others), with no effects on their fills and
/// strokes, not in perspective, and whose symbol `d` holds. The instances in blends, repeats and
/// Intertwine groups are left to Expand, which turns those into plain groups. The instances that
/// add nothing to a clipping region ([`InstanceClip`]) are left out: their art would add to it.
pub(crate) fn expandable_instances(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    instances_under(d, roots, true)
}

/// Those of [`expandable_instances`] that become art on their own, before the envelopes under `roots`
/// expand. An envelope maps its contents from their bounds, in which an instance counts as a square of a
/// fixed size and not as its art, so the instances in an envelope become art together with it.
pub(crate) fn instances_outside_envelopes(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    instances_under(d, roots, false)
}

/// [`expandable_instances`], without `enveloped` leaving out those in envelopes.
fn instances_under(d: &Document, roots: &[NodeId], enveloped: bool) -> Vec<NodeId> {
    fn collect(d: &Document, n: &Node, clip: InstanceClip, enveloped: bool, out: &mut Vec<NodeId>) {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                if !clip.adds_nothing
                    && n.appearance.effects.is_empty()
                    && n.appearance.items.iter().all(|i| i.effects().is_empty())
                    && n.projection().is_none()
                    && d.symbols.iter().any(|s| &s.name == symbol)
                {
                    out.push(n.id);
                }
            }
            NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {}
            NodeKind::Envelope { .. } if !enveloped => {}
            _ => {
                let clip_at = n.clipping_path_index();
                for (i, c) in n.children().into_iter().flatten().enumerate() {
                    collect(d, c, clip.member(n, clip_at == Some(i)), enveloped, out);
                }
            }
        }
    }
    let mut out = vec![];
    for n in roots.iter().filter_map(|r| d.node(*r)) {
        collect(d, n, InstanceClip::of(d, n.id), enveloped, &mut out);
    }
    out
}

pub(super) fn selected_instances(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    let mut out = vec![];
    for id in roots(s, p)? {
        if let Some(n) = d.node(id) {
            n.walk(&mut |c| {
                if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                    out.push(c.id);
                }
            });
        }
    }
    Ok(out)
}

pub(super) fn symbol_break_link(s: &mut Session, p: &Value) -> Result<Value> {
    let mut ids = selected_instances(s, p)?;
    if ids.is_empty() {
        return Err(EngineError::Other("no symbol instances selected".into()));
    }
    let iso = s.doc()?.isolation;
    let mut left = vec![];
    let break_all = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<Vec<NodeId>> {
        let before = d.clone();
        let fresh = d.new_art.get();
        // The own fills and strokes of a group around an instance would paint its art.
        left = before_breaking(d, &mut ids)?;
        let made = d.keep_template_sources(&ids, |d| break_links(d, &ids, "symbol.breakLink"))?;
        fit_made_wraps(&before, d, made.iter().map(|(_, art)| *art))?;
        // Art that is hidden or locked, or in a hidden or locked group or layer, is left out of the
        // selection, as is art on a locked artboard unless the instance it replaces was new art.
        let locks = d.locked_artboards();
        sel.set(made.iter().filter_map(|(inst, art)| {
            let keep = if fresh.contains(inst) {
                crate::cmd::select::is_selectable_on_any_artboard(d, iso, *art)
            } else {
                crate::cmd::select::is_selectable(d, iso, &locks, *art)
            };
            keep.then_some(*art)
        }));
        Ok(made.into_iter().map(|(_, art)| art).collect())
    };
    let (out, effects_left_out) = noting_row_effects_left_out(|| with_dropped(|| s.edit("Break Link to Symbol", break_all)));
    let (out, wrap_dropped) = out?;
    let mut reply = json!({ "ids": ids_json(&out) });
    report_left_because(&mut reply, &left, LEFT_AS_THEY_ARE);
    warn_dropped(&mut reply, wrap_dropped);
    if effects_left_out {
        append_warning(&mut reply, ROW_EFFECTS_LEFT_OUT);
    }
    Ok(reply)
}

pub(super) fn symbol_update(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.update";
    name_param(p, C)?;
    let name = resolve_symbol(&s.doc()?.doc, p, C)?;
    // Redefining the symbol being edited leaves symbol editing mode in the same step.
    let session = s.doc()?.doc.symbol_edit.clone().filter(|e| e.symbol == name);
    // `keepArt` leaves the art as ordinary art instead of replacing it with an instance.
    let keep_art = switch_or(p, "keepArt", false, C)?;
    if session.is_some() {
        if !keep_art && (crate::cmd::given(p, "ids").is_some() || crate::cmd::given(p, "id").is_some()) {
            symbol_art_roots(s, p, keep_art, C)?;
        }
        crate::cmd::settle_interaction(s)?;
        s.end_text_edit();
    }
    let ids = symbol_art_roots(s, p, keep_art, C)?;
    if !keep_art {
        refuse_clipping_path(&s.doc()?.doc, &ids, C, "a symbol instance")?;
    }
    // The art on the editing layer can't redefine it: the symbol would hold an instance of itself.
    if let Some(se) = &session {
        let d = &s.doc()?.doc;
        if ids.iter().any(|i| d.ancestry(*i).is_some_and(|a| a.contains(&se.layer))) {
            return Err(EngineError::Other("a symbol can't hold an instance of itself".into()));
        }
    }
    let (mut art, flows_between_layers) = symbol_art(&s.doc()?.doc, &ids, keep_art)?;
    // Nor can art that holds an instance of it, directly or through the symbols it nests.
    if s.doc()?.doc.art_holds_symbol(&art, &name) {
        return Err(EngineError::Other("a symbol can't hold an instance of itself".into()));
    }
    crate::cmd::threads::keep_shown_text(&s.doc()?.doc, &mut art);
    let (art, size, c) = normalize(art)?;
    let old = natural_size(&s.doc()?.doc, &name);
    let editing = session.is_some();
    // The isolation the kept art is selected in: the one from before symbol editing mode when
    // the step leaves it.
    let iso = match &session {
        Some(se) => se.back_isolation,
        None => s.doc()?.isolation,
    };
    let (id, warning) = crate::cmd::symboledit::edit_out(s, editing, "Redefine Symbol", |d, sel| {
        if editing {
            crate::cmd::symboledit::finish(d, sel);
        }
        let art = d.reid_stored(&art);
        if let Some(sym) = d.symbols.iter_mut().find(|x| x.name == name) {
            sym.art = Arc::new(art);
        }
        set_natural_size(d, &name, Some(size));
        let mut wrap = WrapRefreshBudget::new();
        resize_instances(d, &name, [size.0 / old.0, size.1 / old.1], &mut wrap)?;
        // A nested symbol replaced for one instance stays replaced while the new art has it.
        super::variants::derive_variants(d, &mut wrap)?;
        // Each instance keeps its appearance changes to the objects the new art still has.
        fit_all_overrides(d, &name)?;
        if keep_art {
            // The art stays where it is and stays selected, apart from art that is hidden or
            // locked, in a hidden or locked group or layer, or on a locked artboard.
            let locks = d.locked_artboards();
            sel.set(ids.iter().copied().filter(|i| crate::cmd::select::is_selectable(d, iso, &locks, *i)));
            return Ok((None, wrap.warning()));
        }
        let reg = d.symbol_registration(&name);
        let id = instance_in_place(d, &ids, &name, place_xf(c + reg.offset_from_center(size.0, size.1), size, reg))?;
        sel.set([id]);
        Ok((Some(id), wrap.warning()))
    })?;
    if let Some(warning) = warning {
        s.note_settled_warning(warning);
    }
    if flows_between_layers {
        s.note_settled_warning(FLOWS_BETWEEN_LAYERS);
    }
    if let Some(se) = &session {
        crate::cmd::symboledit::leave_editing(s, se)?;
    }
    Ok(json!({ "name": name, "id": id.map(|i| i.0) }))
}

/// Scale each instance of symbol `name` and of its variants by `by`, across and down, from its middle, so
/// that it shows the symbol's new art at the size that art has: in the layers and in stored art
/// ([`edit_instances`]). The replacements in variants follow ([`super::variants::resize_replacements`]), and
/// area type in the symbols, graph designs, pattern tiles, brushes and opacity masks flows around the
/// instances at their new size. Fails when that exceeds the limit of `wrap`.
fn resize_instances(d: &mut Document, name: &str, by: [f64; 2], wrap: &mut WrapRefreshBudget) -> Result<()> {
    let scale = Affine::scale_non_uniform(by[0], by[1]);
    if scale == Affine::IDENTITY {
        return Ok(());
    }
    let before = d.clone();
    let names = d.symbol_family(name);
    let resize = &mut |n: &mut Node| {
        if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
            *xf *= scale;
        }
    };
    edit_instances(d, &names, Some(&mut *wrap), resize)?;
    super::variants::resize_replacements(d, &names, by);
    refresh_stored_inline_wrap(&before, d, wrap)?;
    Ok(())
}

/// [`fit_overrides`] for each instance of symbol `name` and of its variants, in the layers and in stored
/// art ([`edit_instances`]).
fn fit_all_overrides(d: &mut Document, name: &str) -> Result<()> {
    let names = d.symbol_family(name);
    // Instances show the first definition of a name, so that one tells whether the symbol is dynamic.
    let arts: HashMap<String, Option<Arc<Node>>> =
        d.symbols.iter().rev().filter(|sym| names.contains(&sym.name)).map(|sym| (sym.name.clone(), sym.dynamic.then(|| sym.art.clone()))).collect();
    edit_instances(d, &names, None, &mut |n| {
        let art = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } if !n.extras().symbol_overrides.is_empty() => arts.get(symbol).and_then(Option::as_ref),
            _ => return,
        };
        let mut extras = n.extras_mut();
        match art {
            Some(art) => super::dynamic::fit_parts(&mut extras.symbol_overrides, art),
            None => extras.symbol_overrides.clear(),
        }
    })
}

/// Run `f` on each instance of the symbols `names` in `d`: in the layers, the art of symbols, graph
/// designs, pattern tiles (with the tile that pattern editing's Cancel puts back) and the stored brushes,
/// their opacity masks included. Trees without such an instance stay shared. With `wrap`, area type in the
/// changed brush art is wrapped again, which fails when it exceeds the limit of `wrap`. The caller wraps
/// the type in the other art ([`refresh_stored_inline_wrap`]).
fn edit_instances(d: &mut Document, names: &[String], mut wrap: Option<&mut WrapRefreshBudget>, f: &mut dyn FnMut(&mut Node)) -> Result<()> {
    let mut masks = ChangedMasks::default();
    for tree in d.art_roots_mut() {
        if places_any(tree, names) {
            edit_instances_in(Arc::make_mut(tree), names, &mut masks, f);
        }
    }
    let Some(stored) = d.unknown.get_mut(brush::DOC_KEY).and_then(Value::as_array_mut) else { return Ok(()) };
    let mut wrapped = WrappedMasks::default();
    // An entry that does not parse, or that shows none, stays as it was read, and a changed one keeps the
    // fields the brush definition does not read, as in [`rename_in_brushes`].
    for raw in stored {
        let Ok(mut b) = brush::Brush::from_json(raw.clone()) else { continue };
        if !b.art().into_iter().any(|n| places_any(n, names)) {
            continue;
        }
        let base = json!(b);
        for art in b.art_mut() {
            if !places_any(art, names) {
                continue;
            }
            let old = Arc::new(art.clone());
            edit_instances_in(art, names, &mut masks, f);
            if let Some(wrap) = wrap.as_deref_mut() {
                *art = Arc::unwrap_or_clone(wrapped.resolved(&old, &Arc::new(art.clone()), wrap)?);
            }
        }
        let edited = json!(b);
        if edited != base {
            *raw = crate::cmd::swatch::merge_stored(raw.take(), &base, edited);
        }
    }
    Ok(())
}

/// [`edit_instances`] for the tree `n`. `masks` is for all the trees of one pass, whose objects go on
/// sharing their opacity masks.
fn edit_instances_in(n: &mut Node, names: &[String], masks: &mut ChangedMasks, f: &mut dyn FnMut(&mut Node)) {
    if instance_of(n, names) {
        f(n);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        let edited = masks.changed(&mask.art, |art, masks| {
            let mut art = places_any(art, names).then(|| art.clone())?;
            edit_instances_in(Arc::make_mut(&mut art), names, masks, f);
            Some(art)
        });
        if let Some(art) = edited {
            mask.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        if places_any(c, names) {
            edit_instances_in(Arc::make_mut(c), names, masks, f);
        }
    }
}

/// Is `n` an instance of one of the symbols `names`?
fn instance_of(n: &Node, names: &[String]) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol))
}

/// Does `n`, or a node under it (opacity masks included), place one of the symbols `names`? A mask that
/// objects share is looked at once.
fn places_any(n: &Node, names: &[String]) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |m| found |= instance_of(m, names));
    found
}

/// Is symbol `name`, or a variant of it, placed anywhere Delete Symbol would change art: on the
/// layers, in an opacity mask, or in the art of another symbol, a graph design, a pattern or a brush?
/// `None` when `d` has no such symbol.
pub fn symbol_in_use(d: &Document, name: &str) -> Option<bool> {
    d.symbol(name)?;
    Some(!family_instances(d, name).is_empty() || placed_in_stored_art(d, &d.symbol_family(d.base_symbol(name))))
}

/// The stored brushes of `d` that parse (the default ones show no symbols).
fn stored_brushes(d: &Document) -> Vec<brush::Brush> {
    let stored = d.unknown.get(brush::DOC_KEY).and_then(Value::as_array);
    stored.into_iter().flatten().filter_map(|raw| brush::Brush::from_json(raw.clone()).ok()).collect()
}

/// Calls `f` with each tree of stored art of `d` that Delete Symbol of `names` reaches besides the
/// objects of the layers: the opacity masks on those, the art of the symbols that stay, graph
/// designs, pattern tiles (with the tile that pattern editing's Cancel puts back) and the art of the
/// stored brushes. The symbol being edited is left out: its art is on the editing layer, and
/// [`crate::cmd::symboledit::sync`] writes it back.
fn each_stored_art(d: &Document, names: &[String], f: &mut impl FnMut(&Node)) {
    d.walk(|n| {
        if let Some(mask) = n.extras().mask.as_deref() {
            f(&mask.art);
        }
    });
    let patterns = d.patterns.iter().chain(d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()));
    let kept = d.symbols.iter().filter(|sym| !names.contains(&sym.name) && !is_edited(d, &sym.name)).map(|sym| &*sym.art);
    kept.chain(d.graph_designs.iter().map(|g| &*g.art)).chain(patterns.flat_map(|p| p.art.iter().map(|n| &**n))).for_each(&mut *f);
    stored_brushes(d).iter().flat_map(|b| b.art()).for_each(f);
}

/// Is `name` the symbol being edited?
fn is_edited(d: &Document, name: &str) -> bool {
    d.symbol_edit.as_ref().is_some_and(|e| e.symbol == name)
}

/// Does stored art of `d` ([`each_stored_art`]) place one of the symbols `names`?
fn placed_in_stored_art(d: &Document, names: &[String]) -> bool {
    let mut found = false;
    each_stored_art(d, names, &mut |n| found |= places_any(n, names));
    found
}

/// Delete Symbol in the stored art of `d` ([`each_stored_art`]): its instances of `names` replaced
/// by their art as [`break_links`] places it, or taken out when `expand` is false. One level of
/// nesting: instances that the placed art holds stay. Fails when the instances together make more objects
/// than the command has `left` ([`break_links_within`]), when [`whole_instance_art`] does, and when the art
/// of one in an Intertwine group can't be intertwined, naming command `cmd`; an error can leave `d` part way.
/// Area type in the art
/// wraps around the wrap objects that this leaves there, within the budget of `wraps`. Returns
/// whether the own paint of a group around an instance paints the art put in its place.
fn take_from_stored_art(d: &mut Document, names: &[String], expand: bool, left: &mut u64, wraps: &mut StoredWraps, cmd: &str) -> Result<bool> {
    wraps.earlier = std::mem::take(&mut wraps.unsettled);
    if expand {
        let mut found = vec![];
        each_stored_art(d, names, &mut |n| {
            vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
                if instance_of(m, names) {
                    found.push(m.clone());
                }
            });
        });
        take_costs(left, found.iter().map(|n| expanded_bound(d, n)))?;
    }
    let mut take = Take {
        names,
        expand,
        left,
        wraps,
        in_dynamic: false,
        in_variant: false,
        stored_art: StoredArt::LayerMask,
        placed: vec![],
        rewrapped: vec![],
        painted_over: false,
        place: InstancePlace::default(),
        refused: None,
    };
    let mut masked = vec![];
    d.walk(|n| {
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| places_any(&m.art, names)) {
            masked.push((n.id, mask.clone()));
        }
    });
    for (id, mask) in masked {
        take.place = InstancePlace::of(d, id).in_mask(&mask);
        let art = Arc::new(art_without_instances(d, &mask.art, &mut take));
        if let Some(n) = d.node_mut(id)
            && let Some(mask) = n.extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
    }
    take.place = InstancePlace::default();
    let mut changed = vec![];
    for i in 0..d.symbols.len() {
        if !names.contains(&d.symbols[i].name) && !is_edited(d, &d.symbols[i].name) && places_any(&d.symbols[i].art, names) {
            let art = Arc::clone(&d.symbols[i].art);
            take.in_dynamic = d.symbols[i].dynamic;
            take.stored_art = StoredArt::Symbol(i);
            let name = d.symbols[i].name.clone();
            d.symbols[i].art = symbol_without_instances(d, &name, &art, &mut take);
            changed.push((name, art));
        }
    }
    // The appearance changes and replacements of the instances follow the objects of the changed art;
    // those of a variant's instances follow with its base's.
    changed.retain(|(name, _)| d.variant_base(name).is_none());
    for (name, old) in &changed {
        crate::cmd::symboledit::follow_art_change(d, name, old);
    }
    take.in_dynamic = false;
    take.in_variant = false;
    for i in 0..d.graph_designs.len() {
        if places_any(&d.graph_designs[i].art, names) {
            let art = Arc::clone(&d.graph_designs[i].art);
            take.stored_art = StoredArt::GraphDesign(i);
            d.graph_designs[i].art = Arc::new(art_without_instances(d, &art, &mut take));
        }
    }
    for i in 0..d.patterns.len() {
        let art = std::mem::take(&mut d.patterns[i].art);
        take.stored_art = StoredArt::Pattern(i);
        d.patterns[i].art = pattern_without_instances(d, art, &mut take);
    }
    if let Some(art) = d.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()).map(|p| std::mem::take(&mut p.art)) {
        take.stored_art = StoredArt::CancelTile;
        let art = pattern_without_instances(d, art, &mut take);
        if let Some(p) = d.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()) {
            p.art = art;
        }
    }
    // A changed brush is merged into its entry, which keeps the fields the brush definition does
    // not read, as [`rename_in_brushes`] does.
    let mut stored = d.unknown.get(brush::DOC_KEY).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut changed = false;
    for (i, raw) in stored.iter_mut().enumerate() {
        let Ok(mut b) = brush::Brush::from_json(raw.clone()) else { continue };
        if !b.art().into_iter().any(|n| places_any(n, names)) {
            continue;
        }
        let base = json!(b);
        for (j, art) in b.art_mut().into_iter().enumerate() {
            let before = take.placed.len();
            take.stored_art = StoredArt::Brush(i, j);
            *art = art_without_instances(d, art, &mut take);
            // The check of the document's art below doesn't read the art of brushes.
            crate::cmd::intertwine::check_placed_in(art, &take.placed[before..], cmd)?;
        }
        *raw = crate::cmd::swatch::merge_stored(raw.take(), &base, json!(b));
        changed = true;
    }
    if changed {
        d.unknown.insert(brush::DOC_KEY.into(), Value::Array(stored));
    }
    if let Some(refused) = take.refused {
        return Err(refused);
    }
    crate::cmd::intertwine::check_placed(d, &take.placed, cmd)?;
    Ok(take.painted_over)
}

/// Each variant of a symbol that stays, which shows another symbol in place of an instance of
/// `names`, becomes an ordinary symbol that keeps its art: worked out again from its base, it would
/// lose that replacement once the instance is gone.
fn keep_replacements(d: &mut Document, names: &[String]) {
    for (variant, v) in d.symbol_variants() {
        let Some(base) = d.symbols.iter().find(|sym| sym.name == v.of).filter(|sym| !names.contains(&sym.name)) else { continue };
        let at = |path: &[u32]| vectorcraft_doc::symbol_overrides::part(&base.art, path).is_some_and(|n| instance_of(n, names));
        let lost = v.swaps.iter().any(|swap| at(&swap.path));
        if lost {
            d.set_symbol_variant(&variant, None);
        }
    }
}

/// Identifies stored art across rounds. Layer masks use a shared key because their owners can change.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum StoredArt {
    LayerMask,
    Symbol(usize),
    GraphDesign(usize),
    Pattern(usize),
    CancelTile,
    Brush(usize, usize),
}

/// What [`take_from_stored_art`] takes out of the art it goes through, and what it puts there.
struct Take<'a> {
    names: &'a [String],
    /// Expand the instances; else they go.
    expand: bool,
    /// The objects that paint conversion and instance expansion can still add.
    left: &'a mut u64,
    wraps: &'a mut StoredWraps,
    /// The art is a dynamic symbol's, whose instances may change the opacity and blending mode of
    /// the instance that expands.
    in_dynamic: bool,
    /// The art is a variant's, whose type wraps once its base symbol is settled
    /// ([`super::variants::derive_changed_variants`]).
    in_variant: bool,
    stored_art: StoredArt,
    /// The ids of the art put in place of instances.
    placed: Vec<NodeId>,
    /// The IDs of art that replaces instances and groups that lose their text wrap options.
    /// Settling stored art clears its IDs so they stay separate from any enclosing art.
    rewrapped: Vec<NodeId>,
    /// Whether the own paint of a group around an instance can't become paths, so that it paints the art
    /// put there.
    painted_over: bool,
    /// The place of the art gone through.
    place: InstancePlace,
    /// Why the command fails: the art made so far does not fit in `left`, or [`whole_instance_art`] failed. The
    /// other instances stay then.
    refused: Option<EngineError>,
}

impl Take<'_> {
    /// Make paths of the own fills and strokes of the groups in `n`, a root of stored art, around the
    /// instances that expand ([`before_stored`]). Those in a dynamic symbol stay, as its instances can change
    /// them.
    fn prepare_paint(&mut self, d: &mut Document, n: &mut Node) {
        if self.expand && places_any(n, self.names) {
            let names = self.names;
            let limit = (*self.left).min(max_generated() as u64) as usize;
            let before = n.count_with_masks();
            self.painted_over |= before_stored(d, n, &|c| instance_of(c, names), !self.in_dynamic, limit);
            let added = n.count_with_masks().saturating_sub(before);
            *self.left = self.left.saturating_sub(added as u64);
        }
    }

    /// `art`, a root of stored art that was `before`, with its area type wrapped around the objects it has now
    /// ([`settle_stored_wraps`]). `from` is the count of [`Self::rewrapped`] before the art changed. The type
    /// stays as it is in the art of a variant, and while the art holds instances that the next round expands.
    fn settle_wraps(&mut self, d: &Document, before: Node, art: Node, from: usize) -> Node {
        if self.in_variant {
            self.rewrapped.truncate(from);
            return art;
        }
        let placed = self.rewrapped.get(from..).unwrap_or_default();
        let earlier = placed.iter().find_map(|id| self.wraps.earlier.get(&(self.stored_art, *id)).cloned());
        let (before, mut made) = earlier.map_or_else(|| (Arc::new(before), vec![]), Rc::unwrap_or_clone);
        made.extend_from_slice(placed);
        self.rewrapped.truncate(from);
        let mut nested = vec![];
        if self.expand {
            art.walk(&mut |n| nested.extend(instance_of(n, self.names).then_some(n.id)));
        }
        if !nested.is_empty() {
            let round = Rc::new((before, made));
            self.wraps.unsettled.extend(nested.into_iter().map(|id| ((self.stored_art, id), Rc::clone(&round))));
            return art;
        }
        Arc::unwrap_or_clone(settle_stored_wraps(d, &before, Arc::new(art), &made, &mut self.wraps.budget))
    }
}

/// Stored art as it was before Delete Symbol, and the ids of the objects put in it since.
type Unsettled = Rc<(Arc<Node>, Vec<NodeId>)>;
type UnsettledMap = HashMap<(StoredArt, NodeId), Unsettled>;

/// The text wraps of stored art through the rounds of Delete Symbol ([`take_instances`]).
struct StoredWraps {
    /// The work that wrapping area type again can still take.
    budget: WrapRefreshBudget,
    /// Pending wraps from the previous round, keyed by stored art and instance ID.
    /// Entries stay available for masks that share instance IDs.
    earlier: UnsettledMap,
    /// Pending wraps from this round, keyed by stored art and each instance ID that still needs to expand.
    unsettled: UnsettledMap,
    /// The variants whose art changed, each with whether its wrap objects or its area type did.
    variants: HashMap<String, bool>,
    /// Measures the art on the layers too.
    settled: Settled,
}

impl StoredWraps {
    fn new() -> Self {
        Self {
            budget: WrapRefreshBudget::new(),
            earlier: HashMap::new(),
            unsettled: HashMap::new(),
            variants: HashMap::new(),
            settled: Settled::new(),
        }
    }
}

/// `art` with its instances of `names` expanded or taken out ([`without_instances`]); an empty
/// group when the whole art was an instance that goes.
fn art_without_instances(d: &mut Document, art: &Node, take: &mut Take) -> Node {
    let from = take.rewrapped.len();
    let mut out = art.clone();
    take.prepare_paint(d, &mut out);
    let out = without_instances(d, out, take, false).unwrap_or_else(|| Node::group(d.alloc_id(), vec![]));
    take.settle_wraps(d, art.clone(), out, from)
}

/// [`art_without_instances`] of `art`, the art of symbol `name`. The text wrap options that the art of a
/// variant loses do not count: the variant takes those that its base symbol has in the end. Its type is
/// wrapped again only when its wrap objects or its area type changed.
fn symbol_without_instances(d: &mut Document, name: &str, art: &Arc<Node>, take: &mut Take) -> Arc<Node> {
    take.in_variant = d.variant_base(name).is_some();
    if !take.in_variant {
        return Arc::new(art_without_instances(d, art, take));
    }
    let out = Arc::new(on_copy(|| art_without_instances(d, art, take)));
    *take.wraps.variants.entry(name.to_string()).or_default() |= !same_stored_wrap_inputs(art, &out);
    out
}

/// The art `list` of a pattern with its instances of `names` expanded or taken out.
fn pattern_without_instances(d: &mut Document, mut list: Vec<Arc<Node>>, take: &mut Take) -> Vec<Arc<Node>> {
    if !list.iter().any(|c| places_any(c, take.names)) {
        return list;
    }
    let from = take.rewrapped.len();
    // The objects of a tile wrap one another as those of a layer do.
    let before = Node::group(NodeId(0), list.clone());
    for c in list.iter_mut().filter(|c| places_any(c, take.names)) {
        take.prepare_paint(d, Arc::make_mut(c));
    }
    let out = Node::group(NodeId(0), list_without_instances(d, list, take, None));
    take.settle_wraps(d, before, out, from).children_mut().map(std::mem::take).unwrap_or_default()
}

/// The objects `list` with their instances of `names` expanded or taken out ([`without_instances`]).
/// `clip` identifies the parent's clipping path among them.
fn list_without_instances(d: &mut Document, list: Vec<Arc<Node>>, take: &mut Take, clip: Option<NodeId>) -> Vec<Arc<Node>> {
    list.into_iter()
        .filter_map(|c| {
            if places_any(&c, take.names) {
                let is_clip = clip == Some(c.id);
                without_instances(d, Arc::unwrap_or_clone(c), take, is_clip).map(Arc::new)
            } else {
                Some(c)
            }
        })
        .collect()
}

/// `art`, the expanded art of instance `inst` in a dynamic symbol's art, to take the changes other
/// instances make to `inst`. A changed opacity or blending mode of `inst` adds to the art's own, so
/// that art keeps its own inside a group. (Compositing of `inst` itself has made that group already.)
/// Art that is an instance goes inside a group too: a changed fill of `inst` is not that instance's.
/// The group takes part in a compound shape as `inst` did.
fn with_own_look_inside(mut art: Node, inst: &Node) -> Node {
    let normal = vectorcraft_color::BlendMode::Normal;
    let composited = inst.opacity >= 1.0 && inst.blend == normal && (art.opacity < 1.0 || art.blend != normal);
    if !composited && !matches!(art.kind, NodeKind::SymbolInstance { .. }) {
        return art;
    }
    let wrap = art.extras_mut().wrap.take();
    let mut group = Node::group(inst.id, vec![Arc::new(art)]);
    group.extras_mut().wrap = wrap;
    group.take_shape_mode(inst);
    group.bbox_angle = inst.bbox_angle;
    group
}

/// Is object `id` in the art of a dynamic symbol that is being edited?
fn in_edited_dynamic_art(d: &Document, id: NodeId) -> bool {
    d.symbol_edit
        .as_ref()
        .is_some_and(|e| d.symbols.iter().any(|sym| sym.name == e.symbol && sym.dynamic) && d.ancestry(id).is_some_and(|a| a.contains(&e.layer)))
}

/// `n` with its instances of `names` expanded or taken out ([`take_from_stored_art`]); `None` when
/// `n` itself goes. An instance whose art can't be placed stays. The art takes the instance's id, so
/// what names the instance, such as an appearance change to it, follows to the art. A group whose pieces are
/// then too many to join for its text wrap options loses them ([`stops_joining`]), unless it is a
/// clipping path that clips to where its members overlap or it can be joined once the instances in it
/// that go are expanded too ([`Settled`]).
fn without_instances(d: &mut Document, mut n: Node, take: &mut Take, is_clip: bool) -> Option<Node> {
    if !take.expand && instance_of(&n, take.names) {
        return None;
    }
    if let Some(mask) = n.extras().mask.as_deref().filter(|m| places_any(&m.art, take.names)).cloned() {
        let place = take.place;
        take.place = place.in_mask(&mask);
        let art = Arc::new(art_without_instances(d, &mask.art, take));
        take.place = place;
        if let Some(mask) = n.extras_mut().mask.as_mut() {
            mask.art = art;
        }
    }
    if instance_of(&n, take.names) {
        if take.refused.is_some() {
            return Some(n);
        }
        let art = whole_instance_art(d, &n, take.place).unwrap_or_else(|refused| {
            take.refused = Some(refused);
            None
        });
        let Some(mut art) = art else { return Some(n) };
        if let Some(bound) = drawn_bound(d, &n) {
            take.refused = take_costs(take.left, std::iter::once(past_bound(&art, bound))).err();
        }
        if take.in_dynamic {
            art = with_own_look_inside(art, &n);
        }
        take.wraps.settled.place = take.place;
        take_nested_instance_wrap(&mut art, &n, |art| take.wraps.settled.of(d, art, take.names, !take.in_dynamic));
        art.visible &= n.visible;
        art.locked |= n.locked;
        d.take_instance_id(&mut art, n.id);
        take.placed.push(art.id);
        take.rewrapped.push(art.id);
        return Some(art);
    }
    let place = take.place;
    take.place = place.inside(d, &n);
    let wrapped = n.extras().wrap.is_some_and(runs_inside).then(|| n.clone());
    let clip = n.clipping_path().map(|c| c.id);
    // An envelope maps the art as it mapped the instances.
    let source = if take.expand { vectorcraft_doc::live::envelope_source(&n) } else { None };
    if let Some(children) = n.children_mut() {
        let old = std::mem::take(children);
        *children = list_without_instances(d, old, take, clip);
    }
    vectorcraft_doc::live::keep_envelope_source(&mut n, source);
    take.wraps.settled.place = place;
    if wrapped.is_some_and(|from| stops_joining(&from, &n))
        && !(is_clip && clip_pieces_join(&n))
        && !take.wraps.settled.joins(d, &n, take.names, !take.in_dynamic)
    {
        n.extras_mut().wrap = None;
        note_dropped(true);
        take.rewrapped.push(n.id);
    }
    take.place = place;
    Some(n)
}

/// Copies of art with the nested instances that Delete Symbol expands in later rounds expanded already, to
/// measure what type wraps around in the end.
struct Settled {
    /// The objects that all copies of one command can still make.
    left: u64,
    /// The document of the copies, without the layers.
    scratch: Option<Document>,
    /// The layer whose groups keep their own paint ([`edited_layer_with_overrides`]).
    painted: Option<NodeId>,
    /// The place of the art that is copied.
    place: InstancePlace,
}

impl Settled {
    fn new() -> Self {
        Self { left: MAX_EXPAND_NODES as u64, scratch: None, painted: None, place: InstancePlace::default() }
    }

    /// A copy of `n` with its instances of `names` expanded at every level. The objects keep their ids, and
    /// the art of an instance has the text wrap options of the instance, or its members have them when they
    /// share options. `convert` makes paths of the own
    /// paint of the groups around the instances ([`before_stored`]). `None` when `n` holds no such instance,
    /// and when the copies would make too many objects or take more than [`MAX_DELETE_ROUNDS`] rounds.
    fn of(&mut self, d: &Document, n: &Node, names: &[String], convert: bool) -> Option<Node> {
        if self.left == 0 || !places_any(n, names) {
            return None;
        }
        let scratch = self.scratch.get_or_insert_with(|| {
            let mut scratch = d.clone();
            scratch.layers.clear();
            scratch
        });
        scratch.raise_next_id(d.peek_next_id());
        let left = &mut self.left;
        let mut n = n.clone();
        on_copy(|| {
            for _ in 0..=MAX_DELETE_ROUNDS {
                if convert {
                    let limit = (*left).min(max_generated() as u64) as usize;
                    let before = n.count_with_masks();
                    before_stored(scratch, &mut n, &|c| instance_of(c, names), true, limit);
                    *left = left.saturating_sub(n.count_with_masks().saturating_sub(before) as u64);
                }
                if !expand_level(scratch, &mut n, names, left, self.place)? {
                    return Some(n);
                }
            }
            None
        })
    }

    /// Whether type can run into, or inside, the joined area of the copy of `n` that [`Self::of`] gives.
    fn joins(&mut self, d: &Document, n: &Node, names: &[String], convert: bool) -> bool {
        self.of(d, n, names, convert).is_some_and(|n| pieces_join(&n))
    }

    /// Whether the own paint of the groups around object `id` on the layers of `d` becomes paths. The next
    /// copies are of art in the place of `id`: [`Self::place`] is set for it.
    fn converts(&mut self, d: &Document, id: NodeId) -> bool {
        self.place = InstancePlace::of(d, id);
        self.painted.is_none_or(|layer| !d.ancestry(id).is_some_and(|around| around.contains(&layer)))
    }
}

/// Expand one level of the instances of `names` in `n`, which is at `place`, for [`Settled::of`], but not
/// those in opacity masks. Returns whether it expanded any, or `None` when they make more than `left` objects.
fn expand_level(d: &mut Document, n: &mut Node, names: &[String], left: &mut u64, place: InstancePlace) -> Option<bool> {
    if instance_of(n, names) {
        let bound = expanded_bound(d, n);
        let Some(rest) = left.checked_sub(bound) else {
            *left = 0;
            return None;
        };
        *left = rest;
        let Some(mut art) = expanded_instance(d, n, place) else { return Some(false) };
        if needs_live_instance(n) {
            let Some(rest) = left.checked_sub(past_bound(&art, bound)) else {
                *left = 0;
                return None;
            };
            *left = rest;
        }
        // `d` has no layers to find the role of the instance in.
        art.set_clipping_path(n.is_clipping_path());
        // Members that share options take those of the instance when it is expanded in its turn.
        if !art.replace_shared_text_wrap(n) {
            set_wrap_alone(&mut art, n.extras().wrap);
        }
        art.visible &= n.visible;
        art.id = n.id;
        *n = art;
        return Some(true);
    }
    let mut any = false;
    let place = place.inside(d, n);
    for c in n.children_mut().into_iter().flatten().filter(|c| places_any(c, names)) {
        any |= expand_level(d, Arc::make_mut(c), names, left, place)?;
    }
    Some(any)
}

/// How many levels of nested instances Delete Symbol expands before it gives up.
const MAX_DELETE_ROUNDS: usize = 256;

/// The instances of the symbols `names` on the layers of `d`.
fn layer_instances(d: &Document, names: &[String]) -> Vec<NodeId> {
    let mut v = vec![];
    d.walk(|n| {
        if instance_of(n, names) {
            v.push(n.id);
        }
    });
    v
}

/// Delete Symbol's instances of `names`, on the layers and in stored art (the symbols that stay,
/// patterns, brushes): replaced by their art, or taken out when `expand` is false. Every instance goes
/// before any definition, whatever the order of `names`: expanding an instance of one symbol can bring
/// out instances of another being deleted (nested in its art), which expand in turn while their
/// definitions are still there. Each round expands one level of nesting, so the rounds are capped, and
/// all of them together may make `left` objects. `made` gets the ids of the art made on the layers and
/// of the groups that lose wrap options. A later round can replace some of that art. Area type in stored art
/// is wrapped again within the budget of `wraps`. Returns whether the own paint of a group around an
/// instance can't become paths, so that it paints the new art. An error leaves `d` part way.
fn take_instances(
    d: &mut Document,
    names: &[String],
    expand: bool,
    mut left: u64,
    wraps: &mut StoredWraps,
    cmd: &str,
    made: &mut Vec<NodeId>,
) -> Result<bool> {
    let mut painted_over = false;
    for _ in 0..=MAX_DELETE_ROUNDS {
        let inst = layer_instances(d, names);
        let nested = placed_in_stored_art(d, names);
        if inst.is_empty() && !nested {
            return Ok(painted_over);
        }
        keep_replacements(d, names);
        if expand {
            // Every instance goes, also one whose art a group around it paints all the same.
            let limit = left.min(max_generated() as u64) as usize;
            let mut paint_left = limit;
            painted_over |= !before_targets_with_budget(d, &inst, &mut paint_left)?.is_empty();
            left -= (limit - paint_left) as u64;
            let round = d.clone();
            let settled = &mut wraps.settled;
            settled.painted = edited_layer_with_overrides(d);
            let made_here = break_links_within(d, &inst, Some((names, &mut *settled)), &mut left, cmd)?;
            let art: Vec<NodeId> = made_here.into_iter().map(|(_, art)| art).collect();
            // A later round can put more pieces in a group that an earlier one made, or leave fewer in it.
            let unjoined = drop_unjoined_wraps_unless(&round, d, &art, |d, n| {
                let convert = settled.converts(d, n.id);
                settled.joins(d, n, names, convert)
            });
            made.extend(art);
            made.extend(unjoined);
        } else {
            remove_each(d, &inst)?;
        }
        if nested {
            painted_over |= take_from_stored_art(d, names, expand, &mut left, wraps, cmd)?;
        }
    }
    if !layer_instances(d, names).is_empty() || placed_in_stored_art(d, names) {
        return Err(EngineError::Other("the symbols are nested too deeply to expand their instances".into()));
    }
    Ok(painted_over)
}

pub(super) fn symbol_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.delete";
    // `names` deletes several symbols in one undo step (the Symbols panel's Select All Unused, #4918).
    let names: Vec<String> = match p.get("names") {
        Some(v) => {
            let a = v.as_array().ok_or_else(|| bad(C, "names must be an array of symbol names"))?;
            let mut names = Vec::with_capacity(a.len());
            for n in a {
                let n = n.as_str().ok_or_else(|| bad(C, "names must be an array of symbol names"))?;
                if !names.iter().any(|x: &String| x == n) {
                    names.push(n.to_string());
                }
            }
            if names.is_empty() {
                return Err(bad(C, "names is empty"));
            }
            names
        }
        None => vec![name_param(p, C)?.to_string()],
    };
    let d = &s.doc()?.doc;
    let variants = VariantLookup::default();
    if let Some(name) = names.iter().find(|n| variants.place(d, n).is_none()) {
        return Err(bad(C, format!("no symbol named `{name}`")));
    }
    // A symbol goes with its variants, and a variant's name stands for its base symbol.
    let several = names.len() > 1;
    let mut of_base: HashMap<String, Vec<String>> = HashMap::new();
    for (name, v) in d.symbol_variants() {
        of_base.entry(v.of).or_default().push(name);
    }
    let mut family: Vec<String> = Vec::with_capacity(names.len());
    let mut bases = HashSet::new();
    for base in names.iter().map(|n| variants.base_symbol(d, n)).filter(|base| bases.insert(*base)) {
        family.push(base.to_string());
        family.extend(of_base.remove(base).unwrap_or_default());
    }
    let names = family;
    let expand = switch_or(p, "expandInstances", true, C)?;
    // Deleting the symbol being edited leaves symbol editing mode in the same step.
    let session = s.doc()?.doc.symbol_edit.clone().filter(|e| names.contains(&e.symbol));
    let editing = session.is_some();
    if editing {
        crate::cmd::settle_interaction(s)?;
        s.end_text_edit();
    }
    let label = if several { "Delete Symbols" } else { "Delete Symbol" };
    let delete = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<(bool, [Option<&'static str>; 2])> {
        let before = d.clone();
        let mut wraps = StoredWraps::new();
        if editing {
            crate::cmd::symboledit::finish(d, sel);
        }
        let mut made = vec![];
        let mut clear = |d: &mut Document| take_instances(d, &names, expand, MAX_EXPAND_NODES as u64, &mut wraps, C, &mut made);
        // Expanding an instance may not take a Template Repeater's last source, and deleting it may.
        let painted_over = if expand {
            let all = layer_instances(d, &names);
            d.keep_template_sources(&all, clear)?
        } else {
            clear(d)?
        };
        remove_symbols(d, &names.iter().cloned().collect());
        super::variants::derive_changed_variants(d, &wraps.variants, &mut wraps.budget)?;
        super::variants::without_edited_variants(d, |d| fit_made_wraps(&before, d, made))?;
        super::variants::derive_edited_variants(&before, d, &wraps.variants, &mut wraps.budget)?;
        Ok((painted_over, wraps.budget.stored_warnings()))
    };
    let (out, effects_left_out) = noting_row_effects_left_out(|| with_dropped(|| crate::cmd::symboledit::edit_out(s, editing, label, delete)));
    let ((painted_over, wrap_warnings), wrap_dropped) = out?;
    if let Some(se) = &session {
        crate::cmd::symboledit::leave_editing(s, se)?;
    }
    delete_reply(painted_over, effects_left_out, wrap_dropped, wrap_warnings)
}

/// What Delete Symbol returns: nothing, or its warnings. `wrap_warnings` are about type in stored art that
/// was not wrapped again.
fn delete_reply(painted_over: bool, effects_left_out: bool, wrap_dropped: bool, wrap_warnings: [Option<&'static str>; 2]) -> Result<Value> {
    if !wrap_dropped && !painted_over && !effects_left_out && wrap_warnings == [None, None] {
        return ok();
    }
    let mut reply = json!({});
    if painted_over {
        reply["warning"] = json!(PAINTED_OVER);
        reply["warningDetails"] = json!([PAINTED_OVER]);
    }
    if effects_left_out {
        append_warning(&mut reply, ROW_EFFECTS_LEFT_OUT);
    }
    warn_dropped(&mut reply, wrap_dropped);
    for warning in wrap_warnings.into_iter().flatten() {
        append_warning(&mut reply, warning);
    }
    Ok(reply)
}

pub(super) fn symbol_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.duplicate";
    let d = &s.doc()?.doc;
    let name = d.base_symbol(name_param(p, C)?).to_string();
    let sym = d.symbols.iter().find(|x| x.name == name).cloned().ok_or_else(|| bad(C, format!("no symbol named `{name}`")))?;
    check_shared_masks([&*sym.art])?;
    let given = crate::cmd::trimmed_param(p, "newName", C)?;
    let new = d.unique_symbol_name(&given.map_or_else(|| format!("{} copy", name.trim()), str::to_string));
    let size = natural_size(d, &name);
    let reg = d.symbol_registration(&name);
    let export = d.symbol_export_type(&name);
    let nine = d.symbol_nine_slice(&name);
    let pixel = d.symbol_pixel_aligned(&name);
    s.edit("Duplicate Symbol", |d, _| {
        let art = d.reid_stored(&sym.art);
        d.symbols.push(Symbol { dynamic: sym.dynamic, name: new.clone(), art: Arc::new(art) });
        set_natural_size(d, &new, Some(size));
        d.set_symbol_registration(&new, reg);
        d.set_symbol_export_type(&new, export);
        d.set_symbol_nine_slice(&new, nine);
        d.set_symbol_pixel_aligned(&new, pixel);
        Ok(())
    })?;
    Ok(json!({ "name": new, "registration": reg.0, "exportType": export.id(), "nineSlice": nine.map_or(Value::Null, SymbolNineSlice::to_value) }))
}

pub(super) fn symbol_replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.replace";
    name_param(p, C)?;
    let name = resolve_symbol(&s.doc()?.doc, p, C)?;
    // A nested instance of dynamic instances' art, for those instances alone.
    if let Some((ids, path)) = super::variants::nested_target(s, p)? {
        return super::variants::replace_nested(s, p, &ids, path, &name, C);
    }
    let ids = selected_instances(s, p)?;
    if ids.is_empty() {
        return Err(EngineError::Other("no symbol instances selected".into()));
    }
    // Instances that already show the symbol leave the document as it is, and no undo step is added.
    crate::cmd::colorcmds::edit_if_changed(s, "Replace Symbol", |before, d| {
        d.keep_template_sources(&ids, |d| -> Result<()> {
            let new = natural_size(d, &name);
            let variants = VariantLookup::default();
            for id in &ids {
                let (old, other) = match d.node(*id).map(|n| &n.kind) {
                    // An instance of a variant already shows its base symbol, with its own changes.
                    Some(NodeKind::SymbolInstance { symbol, .. }) if variants.base(d, symbol) == Some(name.as_str()) => continue,
                    Some(NodeKind::SymbolInstance { symbol, .. }) => (natural_size(d, symbol), *symbol != name),
                    _ => continue,
                };
                let Some(n) = d.node_mut(*id) else { continue };
                if let NodeKind::SymbolInstance { symbol, xf } = &mut n.kind {
                    *symbol = name.clone();
                    *xf *= Affine::scale_non_uniform(new.0 / old.0, new.1 / old.1);
                }
                // An override's path names an object of the old symbol's art.
                if other && !n.extras().symbol_overrides.is_empty() {
                    n.extras_mut().symbol_overrides.clear();
                }
            }
            fit_overrides(d, &ids);
            Ok(())
        })?;
        Ok(((), ids.iter().any(|id| before.node(*id) != d.node(*id))))
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

/// How far a transform coefficient may be from Reset Transformation's for the instance to count as
/// already reset.
const RESET_TOLERANCE: f64 = 1e-9;

/// The transform Reset Transformation gives instance `n` of the document of `boxes`: its symbol's
/// own scale, without rotation, shear or reflection, with the center of its art's bounding box
/// where it is. `None` when [`reset_transformation_changes`] is false for `n`.
fn reset_transformation(boxes: &vectorcraft_doc::SymbolBoxes, n: &Node) -> Option<Affine> {
    let d = boxes.document();
    if !reset_transformation_changes(d, n) {
        return None;
    }
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let scale = d.symbol_natural_xf(symbol);
    // The art's box in symbol space (the ±HALF square when the art cannot be measured): its
    // center keeps its place on the page.
    let art = boxes.art_bounds(symbol).unwrap_or_else(|| craft_geom::Rect::new(-HALF, -HALF, HALF, HALF));
    let center = xf.transform_rect_bbox(art).center();
    Some(Affine::translate(center - scale * art.center()) * scale)
}

/// Does Reset Transformation change `n`? True for an instance of a symbol `d` holds, not in
/// perspective, whose scale, rotation, shear or reflection differs from the symbol's own scale
/// (its stored natural size, or the art unscaled when that size is not positive and finite).
/// It does not measure the art.
pub fn reset_transformation_changes(d: &Document, n: &Node) -> bool {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return false };
    if n.extras().perspective.is_some() || !d.symbols.iter().any(|s| s.name == *symbol) {
        return false;
    }
    let natural = d.symbol_natural_xf(symbol).as_coeffs();
    xf.as_coeffs()[..4].iter().zip(&natural[..4]).any(|(a, b)| (a - b).abs() > RESET_TOLERANCE)
}

pub(super) fn symbol_instance_reset_transform(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = selected_instances(s, p)?;
    if ids.is_empty() {
        return Err(EngineError::Other("no symbol instances selected".into()));
    }
    let d = &s.doc()?.doc;
    let boxes = d.symbol_boxes();
    let changes: Vec<(NodeId, Affine)> = ids.iter().filter_map(|id| Some((*id, reset_transformation(&boxes, d.node(*id)?)?))).collect();
    if !changes.is_empty() {
        s.edit("Reset Transformation", |d, _| {
            for (id, new) in &changes {
                if let Some(NodeKind::SymbolInstance { xf, .. }) = d.node_mut(*id).map(|n| &mut n.kind) {
                    *xf = *new;
                }
            }
            Ok(())
        })?;
    }
    let changed: Vec<NodeId> = changes.iter().map(|(id, _)| *id).collect();
    Ok(json!({ "ids": ids_json(&changed) }))
}

pub(super) fn symbol_set_current(s: &mut Session, p: &Value) -> Result<Value> {
    let name = resolve_symbol(&s.doc()?.doc, p, "symbol.setCurrent")?;
    set_unknown(s, CURRENT_SYMBOL, Some(json!(name)))?;
    ok()
}

pub(super) fn symbol_select_instances(s: &mut Session, p: &Value) -> Result<Value> {
    let name = resolve_symbol(&s.doc()?.doc, p, "symbol.selectInstances")?;
    let ids = family_instances(&s.doc()?.doc, &name);
    let n = ids.len();
    s.select(|_, sel| sel.set(ids))?;
    Ok(json!({ "count": n }))
}

// ---------- symbolism tools ----------

fn points(p: &Value, cmd: &str) -> Result<Vec<Point>> {
    Ok(samples(p, cmd)?.into_iter().map(|(q, _)| q).collect())
}

/// The stroke's points, each with its pen pressure: the third number of `[x, y, pressure]`, kept
/// within 0..1, and 1 for a point that gives none (or null). A pressure that isn't a number is an
/// error.
fn samples(p: &Value, cmd: &str) -> Result<Vec<(Point, f64)>> {
    let a = p.get("points").and_then(Value::as_array).ok_or_else(|| bad(cmd, "missing points [[x,y]…]"))?;
    let mut v = Vec::with_capacity(a.len());
    for q in a {
        // The pressure is checked first: a point skipped for its coordinates still has a bad one refused.
        let pressure = match q.get(2) {
            None | Some(Value::Null) => 1.0,
            Some(f) => f.as_f64().filter(|f| f.is_finite()).ok_or_else(|| bad(cmd, format!("a point's pressure must be a number, not {f}")))?,
        };
        let (Some(x), Some(y)) = (q.get(0).and_then(Value::as_f64), q.get(1).and_then(Value::as_f64)) else { continue };
        v.push((Point::new(x, y), pressure.clamp(0.0, 1.0)));
    }
    if v.is_empty() || v.iter().any(|(q, _)| !q.x.is_finite() || !q.y.is_finite()) {
        return Err(bad(cmd, "points must be finite [x,y] pairs"));
    }
    Ok(v)
}

/// The fill of the graphic style `p` names with `style`. None with no name, or with one the
/// document has no style for: no style is applied then.
fn style_paint(d: &Document, p: &Value) -> Option<Paint> {
    str_param(p, "style").and_then(|n| d.graphic_styles.iter().find(|g| g.name == n)).map(|g| g.appearance.fill_paint())
}

/// The fill of the graphic style the Symbol Styler applies: the style `style` names, which the
/// Graphic Styles panel's selection sets. A name the document has no style for, or a value that is
/// neither a name nor null, is an error. With `optional` (Average, which moves the amount each
/// instance already has) no name (left out or null), or a style without a fill, gives None;
/// otherwise both are errors, since the instance's fill is the only part of a style an instance
/// draws.
fn chosen_style_fill(d: &Document, p: &Value, optional: bool, cmd: &str) -> Result<Option<Paint>> {
    let fill = match p.get("style") {
        None | Some(Value::Null) if optional => return Ok(None),
        None | Some(Value::Null) => return Err(bad(cmd, "no graphic style chosen: select one in the Graphic Styles panel")),
        Some(Value::String(n)) => {
            let style = d.graphic_styles.iter().find(|g| g.name == *n).ok_or_else(|| bad(cmd, format!("unknown graphic style `{n}`")))?;
            (style.appearance.fill_paint(), n)
        }
        Some(v) => return Err(bad(cmd, format!("`style` must be a graphic style's name, not {v}"))),
    };
    match fill {
        (Paint::None, _) if optional => Ok(None),
        (Paint::None, n) => Err(bad(cmd, format!("graphic style `{n}` has no fill to apply"))),
        (paint, _) => Ok(Some(paint)),
    }
}

/// Deterministic per-point jitter in [-1, 1]² (so previews re-applied on the snapshot agree).
pub(super) fn jitter(i: usize, q: Point) -> (f64, f64, f64) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ i as u64;
    for v in [(q.x * 16.0).round() as i64 as u64, (q.y * 16.0).round() as i64 as u64] {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        h ^= h >> 29;
    }
    let f = |k: u32| ((h.rotate_left(k * 21) & 0xffff) as f64 / 65535.0) * 2.0 - 1.0;
    (f(0), f(1), f(2))
}

/// The Symbol Set Density the Symbol Sprayer gives a new set when none is given.
pub(crate) const DEFAULT_SPRAY_DENSITY: f64 = 5.0;

pub(super) fn symbol_spray(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.spray";
    let pts = points(p, C)?;
    let st = s.doc()?;
    let name = resolve_symbol(&st.doc, p, C)?;
    let radius = crate::cmd::number_in(p, "radius", 40.0, (1.0, 2000.0), C)?;
    let density = crate::cmd::number_in(p, "density", DEFAULT_SPRAY_DENSITY, (1.0, 10.0), C)?;
    let scale = crate::cmd::number_in(p, "scale", 1.0, (0.01, 100.0), C)?;
    let alt = switch_or(p, "alt", false, C)?;
    let modes = spray_modes(p, C)?;
    crate::cmd::paint::check_keep_model(p, C)?;
    let stain = match color_param(p, "color", C)? {
        Some(c) => crate::cmd::paint::new_color(s, p, c),
        None => s.paint.fill.color().unwrap_or(Color::BLACK),
    };
    if let Some(v) = p.get("style").filter(|v| !v.is_string()) {
        return Err(bad(C, format!("`style` must be a graphic style's name, not {v}")));
    }
    let style = style_paint(&st.doc, p);
    // Style: User Defined uses the style `style` names, so one the document does not have is an error.
    if let Some(n) = str_param(p, "style").filter(|n| !modes.style && !st.doc.graphic_styles.iter().any(|g| g.name == *n)) {
        return Err(bad(C, format!("unknown graphic style `{n}`")));
    }
    let size = natural_size(&st.doc, &name);
    let set = st.selection.objects.first().copied().filter(|id| st.selection.len() == 1 && st.doc.node(*id).is_some_and(is_symbol_set));
    // Only a new Symbol Set needs a layer that takes new art.
    let parent = if alt || set.is_some() { st.insertion_parent() } else { st.target_parent()? };
    if alt {
        // Remove instances of this symbol under the brush (within the set, or anywhere; in isolation
        // mode, within the isolated object).
        let d = &st.doc;
        let scope: Vec<NodeId> = match set {
            Some(g) => d.node(g).and_then(|n| n.children()).map(|c| c.iter().map(|c| c.id).collect()).unwrap_or_default(),
            None => family_instances(d, &name),
        };
        let variants = VariantLookup::default();
        let doomed: Vec<NodeId> = scope
            .into_iter()
            .filter(|id| {
                d.node(*id).is_some_and(|n| {
                    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if variants.base_symbol(d, symbol) == name)
                        && n.geometric_bounds().is_some_and(|b| pts.iter().any(|q| q.distance(b.center()) <= radius))
                }) && vectorcraft_tools::in_isolation(d, st.isolation, *id)
            })
            .collect();
        let n = doomed.len();
        if n > 0 {
            s.edit("Symbol Sprayer", |d, _| remove_each(d, &doomed))?;
        }
        return Ok(json!({ "count": n }));
    }
    let side = natural_side(&st.doc, &name);
    // The symbol's longest side as drawn at its own size: its art's, when it has no recorded size.
    let recorded = stored_natural_size(&st.doc, &name).filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0);
    let extent = match recorded {
        Some((w, h)) => w.max(h),
        None => {
            let art = st.doc.symbol_art_bounds(&name).map(|r| r.width().max(r.height()));
            art.filter(|e| e.is_finite() && *e > 0.0).unwrap_or(size.0.max(size.1))
        }
    };
    // The scale a new instance is placed at, before the User Defined size jitter. Size: Average is
    // the mean size on the page under the brush, of any symbol, or the symbol's own size with none
    // there (not `scale`).
    let placed_scale = |near: Option<&Mean>| {
        if modes.size { near.map(|m| m.size / side).filter(|k| k.is_finite() && *k > 0.0).unwrap_or(1.0) } else { scale }
    };
    // The instances the selected set has, for the values a new one takes as their average.
    let existing = set.filter(|_| modes.any_average()).map(|g| {
        let d = &st.doc;
        let mut sides = Sides::new();
        let looks = d.node(g).and_then(|n| n.children()).into_iter().flatten().filter_map(|c| look(d, c, &mut sides)).collect();
        Grid::new(looks, radius)
    });
    // Each instance to add: where, the mean of the set's instances under the brush there, and the
    // direction of the stroke there (None while the pointer has not moved).
    let mut placed: Vec<(Point, Option<Mean>, Option<Vec2>)> = vec![];
    for (i, q) in pts.iter().enumerate() {
        let (jx, jy, _) = jitter(i, *q);
        let c = Point::new(q.x + jx * radius * 0.5, q.y + jy * radius * 0.5);
        let near = existing.as_ref().and_then(|g| g.mean(*q, radius, modes.scrunch));
        // Keep instances at least this far apart along the stroke (denser = closer), by the size
        // the instance is placed at.
        let min_gap = extent * placed_scale(near.as_ref()) * spacing(density);
        // Scrunch: Average spaces new instances as the ones under the brush are spaced.
        let gap = near.as_ref().and_then(|m| m.gap).filter(|_| modes.scrunch).unwrap_or(min_gap);
        if placed.last().is_some_and(|(l, ..)| l.distance(c) < gap) && i > 0 {
            continue;
        }
        let along = pts.get(i + 1).unwrap_or(q).to_vec2() - pts.get(i.saturating_sub(1)).unwrap_or(q).to_vec2();
        placed.push((c, near, (along.hypot() > 1e-9).then_some(along)));
    }
    let count = placed.len();
    let reg = s.doc()?.doc.symbol_registration(&name);
    let id = s.edit("Symbol Sprayer", |d, sel| {
        let mut nodes = vec![];
        for (i, (c, near, along)) in placed.iter().enumerate() {
            let (_, _, js) = jitter(i + 7, *c);
            let near = near.as_ref();
            // User Defined: the symbol's own size, turned the way the stroke runs, opaque, stained
            // with the fill color and given the style, each in full. Size: Average has no size jitter.
            let k = if modes.size { placed_scale(near) } else { scale * (1.0 + js * 0.1) };
            let angle = if modes.spin { near.map_or(0.0, |m| m.angle) } else { along.map_or(0.0, |v| v.atan2()) };
            let turn = Affine::translate(c.to_vec2()) * Affine::rotate(angle) * Affine::translate(-c.to_vec2());
            let id = d.alloc_id();
            let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: name.clone(), xf: turn * place_xf(*c, size, reg) * Affine::scale(k) });
            if modes.screen
                && let Some(m) = near
            {
                n.opacity = (m.opacity as f32).clamp(0.0, 1.0);
            }
            // The stain and the style are both the instance's fill: the style, set last, replaces
            // the stain, an averaged one too when the instances under the brush have a fill.
            let averaged = near.filter(|m| m.amount > 0.0).and_then(|m| Some((m.paint.clone()?, m.amount as f32)));
            let mut fill = if modes.stain { averaged.clone() } else { Some((Paint::solid(stain), 1.0)) };
            if modes.style {
                fill = averaged.or(fill);
            } else if let Some(paint) = style.as_ref().filter(|p| !matches!(p, Paint::None)) {
                // A style without a fill (the default style) gives none.
                fill = Some((paint.clone(), 1.0));
            }
            if let Some((paint, amount)) = fill {
                let mut f = FillLayer::new(paint);
                f.opacity = amount.clamp(0.0, 1.0);
                n.appearance.items.insert(0, AppearanceItem::Fill(f));
            }
            nodes.push(n);
        }
        let gid = match set {
            Some(g) => {
                for n in nodes {
                    d.insert(Some(g), usize::MAX, n)?;
                }
                g
            }
            None => {
                let gid = d.alloc_id();
                let mut g = Node::group(gid, nodes.into_iter().map(Arc::new).collect());
                g.name = Some(SYMBOL_SET.into());
                d.insert(parent, usize::MAX, g)?;
                gid
            }
        };
        // A new set has the density it is sprayed at; more instances sprayed into a set leave the
        // density the set has.
        if set.is_none() {
            record_set_density(d, &[gid], density);
        }
        sel.set([gid]);
        Ok(gid)
    })?;
    Ok(json!({ "id": id.0, "count": count }))
}

pub(super) fn instance_center(n: &Node) -> Option<Point> {
    match &n.kind {
        NodeKind::SymbolInstance { xf, .. } => Some(*xf * Point::ZERO),
        _ => None,
    }
}

pub(super) fn symbol_adjust(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.adjust";
    let tool = str_param(p, "tool").ok_or_else(|| bad(C, "missing `tool`"))?.to_string();
    if !["shift", "scrunch", "size", "spin", "stain", "screen", "style"].contains(&tool.as_str()) {
        return Err(bad(C, format!("unknown tool `{tool}`")));
    }
    crate::cmd::paint::check_keep_model(p, C)?;
    let pts = samples(p, C)?;
    let radius = crate::cmd::number_in(p, "radius", 40.0, (1.0, 2000.0), C)?;
    let intensity = crate::cmd::number_in(p, "intensity", 5.0, (1.0, 10.0), C)? / 10.0;
    let alt = switch_or(p, "alt", false, C)?;
    let use_pressure = switch_or(p, "usePressure", false, C)?;
    let proportional = switch_or(p, "proportional", true, C)?;
    let affects_density = switch_or(p, "affectsDensity", false, C)?;
    let shift = switch_or(p, "shift", false, C)?;
    // The Symbol Shifter has no Method.
    let method = if tool == "shift" { method_param(p, C).map(|_| Method::UserDefined)? } else { method_param(p, C)? };
    // Refused while an object of a dynamic instance's art is selected: the instance stays as it is.
    crate::cmd::edit::refuse_symbol_part(s)?;
    let st = s.doc()?;
    let color = match color_param(p, "color", C)? {
        Some(c) => crate::cmd::paint::new_color(s, p, c),
        None => s.paint.fill.color().unwrap_or(Color::BLACK),
    };
    // The Symbol Styler applies the fill of the style chosen in the Graphic Styles panel, and
    // applies nothing without one.
    let style_fill = if tool == "style" { chosen_style_fill(&st.doc, p, method == Method::Average && !shift, C)? } else { None };
    let candidates: Vec<NodeId> = {
        let d = &st.doc;
        let mut v = if st.selection.is_empty() { all_instances(d) } else { instances_in(st.selection.objects.iter().filter_map(|id| d.node(*id))) };
        let editable = st.editable_in_isolation();
        v.retain(|id| editable(*id));
        v
    };
    let label = match tool.as_str() {
        "shift" => "Symbol Shifter",
        "scrunch" => "Symbol Scruncher",
        "size" => "Symbol Sizer",
        "spin" => "Symbol Spinner",
        "stain" => "Symbol Stainer",
        "screen" => "Symbol Screener",
        _ => "Symbol Styler",
    };
    // Random: each instance's share of the tool's change, from none of it to twice it, the same
    // for the whole stroke (and for every preview of it).
    let first = pts.first().map_or(Point::ZERO, |(q, _)| *q);
    let share = |id: NodeId| if method == Method::Random { jitter(id.0 as usize, first).0 + 1.0 } else { 1.0 };
    // Shift with the Symbol Shifter: the instances under the brush come one place forward among
    // their siblings (with `alt`, go one place backward), once for the whole stroke.
    if tool == "shift" && shift {
        let isolated = st.isolation;
        let count = crate::cmd::colorcmds::edit_if_changed(s, label, |_, d| {
            let under: std::collections::HashSet<NodeId> = candidates
                .iter()
                .copied()
                .filter(|id| Some(*id) != isolated)
                .filter(|id| {
                    d.node(*id).and_then(instance_center).is_some_and(|c| {
                        pts.iter().any(|(q, pressure)| (if use_pressure { *pressure } else { intensity }) > 0.0 && c.distance(*q) < radius)
                    })
                })
                .collect();
            let moved = restack(d, &under, alt)?;
            Ok((moved, moved > 0))
        })?;
        return Ok(json!({ "count": count }));
    }
    // Shift with the Symbol Stainer or the Symbol Styler: the paint an instance's stain or style
    // moves toward, and the share of the brush's strength it moves by. Shift with the Symbol Sizer
    // keeps the instances where they are, Resizing Affects Density included.
    let recolor = match tool.as_str() {
        "stain" if shift => Some((Paint::solid(color), 0.15)),
        "style" if shift => style_fill.clone().map(|f| (f, 1.0)),
        _ => None,
    };
    let spread = affects_density && !shift;
    // No undo step when no instance changes (none under the brush, or Average with each at the mean).
    let count = crate::cmd::colorcmds::edit_if_changed(s, label, |orig, d| {
        let placements = orig.corner_placements(candidates.iter().copied().filter(|_| tool == "spin"));
        let mut touched = std::collections::BTreeSet::new();
        // The instances whose top fill this stroke took off: Alt leaves the fills under it alone.
        let mut taken_off = std::collections::BTreeSet::new();
        let mut sides = Sides::new();
        for (j, (q, pressure)) in pts.iter().enumerate() {
            let delta = j.checked_sub(1).and_then(|i| pts.get(i)).map_or(Vec2::ZERO, |(prev, _)| *q - *prev);
            // Use Pressure Pen: the pen's pressure at the point is the intensity there.
            let strength = if use_pressure { *pressure } else { intensity };
            // Average: the mean of the instances under the brush, as they are at this point.
            let target = (method == Method::Average)
                .then(|| {
                    let under = |n: &&Node| instance_center(n).is_some_and(|c| c.distance(*q) <= radius);
                    let looks: Vec<_> = candidates.iter().filter_map(|id| d.node(*id).filter(under).and_then(|n| look(d, n, &mut sides))).collect();
                    mean(&looks.iter().collect::<Vec<_>>(), *q, false)
                })
                .flatten();
            for id in &candidates {
                let Some(c) = d.node(*id).and_then(instance_center) else { continue };
                let dist = c.distance(*q);
                if dist > radius {
                    continue;
                }
                let w = strength * (1.0 - dist / radius).max(0.0);
                if w <= 0.0 {
                    continue;
                }
                // Shift with the Symbol Stainer or the Symbol Styler: the instance keeps the amount
                // of its stain or style, and its paint moves toward the color or the style. An
                // instance without one, or without a size, is left as it is.
                if let Some((to, step)) = &recolor {
                    let fill = d.node(*id).and_then(|n| look(d, n, &mut sides)).and_then(|l| l.fill);
                    touched.extend(recolor_keeping_amount(d, *id, fill, to, step * w).then_some(*id));
                    continue;
                }
                // Average needs the instance's own values, so it leaves an instance without a size
                // as it is; the other methods change it as before.
                // The instance's own values are read for Average only.
                let own = (method == Method::Average).then(|| d.node(*id).and_then(|n| look(d, n, &mut sides))).flatten();
                let avg = match (method, &target, own) {
                    (Method::Average, Some(t), Some(cur)) => Some((t, cur)),
                    // No mean under the brush (every instance there without a size), or none of
                    // its own.
                    (Method::Average, ..) => continue,
                    _ => None,
                };
                // Average leaves an instance that already has the mean as it is.
                let at_mean = avg.as_ref().is_some_and(|(t, cur)| match tool.as_str() {
                    "scrunch" => {
                        let out = (c - t.middle).hypot();
                        out <= 1e-9 || (t.reach - out).abs() < 1e-9
                    }
                    "size" => (t.size / cur.size - 1.0).abs() < 1e-9,
                    "spin" => wrap_angle(t.angle - cur.angle).abs() < 1e-9,
                    "stain" | "style" => {
                        (t.amount - cur.fill.as_ref().map_or(0.0, |f| f.1)).abs() < 1e-6 && (cur.fill.is_some() || t.paint.is_none())
                    }
                    "screen" => (t.opacity - cur.opacity).abs() < 1e-6,
                    _ => false,
                });
                if at_mean {
                    continue;
                }
                let Some(n) = d.node_mut(*id) else { continue };
                // Counted only when it changes: Random can give an instance no share of the change.
                let before = n.clone();
                let about = |m: Affine| Affine::translate(c.to_vec2()) * m * Affine::translate(-c.to_vec2());
                let share = share(*id);
                match tool.as_str() {
                    "shift" => n.transform(Affine::translate(delta * w.min(1.0)), false),
                    "scrunch" => {
                        let v = match &avg {
                            // Toward the instances' mean distance from their middle.
                            Some((t, _)) => {
                                let out = c - t.middle;
                                if out.hypot() > 1e-9 { out * ((t.reach - out.hypot()) / out.hypot() * w.min(1.0)) } else { Vec2::ZERO }
                            }
                            None => (*q - c) * (0.15 * w * share) * if alt { -1.0 } else { 1.0 },
                        };
                        n.transform(Affine::translate(v), false);
                    }
                    "size" => {
                        let k = match &avg {
                            Some((t, cur)) => (t.size / cur.size).powf(w.min(1.0)),
                            None => (1.0 + 0.08 * w).powf(if alt { -share } else { share }),
                        };
                        // Without Proportional Resizing a drag resizes along its own direction: a
                        // level drag the width, an upright one the height. A click resizes both.
                        // The first point of a drag takes the direction to the second.
                        let along = if j > 0 { delta } else { pts.get(1).map_or(Vec2::ZERO, |(next, _)| *next - *q) };
                        let (kx, ky) = if proportional || avg.is_some() || along.hypot() <= 1e-9 {
                            (k, k)
                        } else {
                            let level = along.x.abs() / (along.x.abs() + along.y.abs());
                            (k.powf(2.0 * level), k.powf(2.0 * (1.0 - level)))
                        };
                        n.transform(about(Affine::scale_non_uniform(kx, ky)), false);
                        // Resizing Affects Density: instances move away from the brush's center as
                        // they grow and toward it as they shrink. Shift keeps the instances where
                        // they are, so the set's density stays as it was.
                        if spread {
                            n.transform(Affine::translate((c - *q) * ((kx * ky).sqrt() - 1.0)), false);
                        }
                    }
                    "spin" => {
                        let a = match (&avg, method) {
                            (Some((t, cur)), _) => wrap_angle(t.angle - cur.angle) * w.min(1.0),
                            // A turn either way, whichever way the drag runs.
                            (None, Method::Random) => 0.1 * w * (share - 1.0),
                            // Turn towards the drag direction; a click spins a little.
                            (None, _) if delta.hypot() > 1e-9 => (c - *q).cross(delta).signum() * 0.1 * w,
                            (None, _) => 0.05 * w,
                        };
                        let turn = about(Affine::rotate(if alt && avg.is_none() { -a } else { a }));
                        let sc = vectorcraft_doc::Scaling::default().for_edit();
                        let placement = placements.get(id).copied().unwrap_or(Affine::IDENTITY);
                        n.start_corner_axes(placement, Some((turn, sc.repeater_extent)));
                        n.transform(turn, sc);
                    }
                    "stain" | "style" => {
                        // The Styler's paint is the chosen style's fill; Average, which may have
                        // none, takes the paint the instances already have.
                        let paint = if tool == "style" { style_fill.clone() } else { Some(Paint::solid(color)) };
                        let (paint, o) = match &avg {
                            // Toward the mean amount, keeping the stain or style the instance has
                            // (one at no opacity is none).
                            Some((t, look)) => {
                                let (own, cur) = look.fill.clone().filter(|(_, o)| *o > 0.0).map_or((None, 0.0), |(p, o)| (Some(p), o));
                                let Some(paint) = own.or(t.paint.clone()).or(paint) else { continue };
                                (paint, (cur + (t.amount - cur) * w.min(1.0)) as f32)
                            }
                            None => {
                                let Some(paint) = paint else { continue };
                                if alt && taken_off.contains(id) {
                                    continue;
                                }
                                let top = n.appearance.fill().filter(|f| f.visible && f.paint == paint).map(|f| f.opacity);
                                // Alt with the Styler takes off only the style: an instance whose fill
                                // is another paint (a stain) keeps it.
                                if tool == "style" && alt && top.is_none() {
                                    continue;
                                }
                                let cur = top.unwrap_or(0.0);
                                // The style goes on gradually, by the brush's strength there: in
                                // full at the center at full intensity or pressure. Alt takes it off
                                // the same way.
                                let step = match (tool.as_str(), method) {
                                    ("style", Method::Random) => (w * share / 2.0) as f32,
                                    ("style", _) => w as f32,
                                    _ => (0.15 * w * share) as f32,
                                };
                                (paint, if alt { cur - step } else { cur + step })
                            }
                        };
                        taken_off.extend(set_fill_amount(&mut n.appearance, paint, o).then_some(*id));
                    }
                    _ => {
                        let step = (0.1 * w * share) as f32;
                        n.opacity = match &avg {
                            // The mean may be below the 5% the Screener otherwise stops at.
                            Some((t, _)) => (n.opacity + ((t.opacity - f64::from(n.opacity)) * w.min(1.0)) as f32).clamp(0.0, 1.0),
                            None if alt => (n.opacity + step).min(1.0),
                            None => (n.opacity - step).max(0.05),
                        };
                    }
                }
                if *n != before {
                    touched.insert(*id);
                }
            }
        }
        // An instance the stroke moved away and back again, or reached but left as it was (at a
        // limit already), is not counted.
        touched.retain(|id| d.node(*id) != orig.node(*id));
        Ok((touched.len(), !touched.is_empty()))
    })?;
    Ok(json!({ "count": count }))
}

/// Give an instance's stain or style the paint `paint` at `amount`. A visible top fill that already
/// has the paint only changes its amount, and is taken off alone at 0. Otherwise the paint replaces
/// every fill. Returns whether the top fill was taken off alone.
fn set_fill_amount(look: &mut vectorcraft_doc::Appearance, paint: Paint, amount: f32) -> bool {
    let top = look.items.iter().rposition(|i| matches!(i, AppearanceItem::Fill(_)));
    if let Some(at) = top.filter(|_| look.fill().is_some_and(|f| f.visible && f.paint == paint)) {
        if amount <= 0.0 {
            look.items.remove(at);
            return true;
        }
        if let Some(AppearanceItem::Fill(f)) = look.items.get_mut(at) {
            f.opacity = amount.min(1.0);
        }
        return false;
    }
    look.items.retain(|i| !matches!(i, AppearanceItem::Fill(_)));
    if amount > 0.0 {
        let mut f = FillLayer::new(paint);
        f.opacity = amount.min(1.0);
        look.items.insert(0, AppearanceItem::Fill(f));
    }
    false
}

/// Move the paint of instance `id`'s stain or style (`fill`, its topmost fill with the amount)
/// toward `to` by `t`. The fill keeps its amount and everything else it has, and the instance's
/// other appearance items stay as they are. A paint with no form between it and `to` (a solid
/// color and a pattern, say) takes `to` at once, so repeated strokes below half strength still
/// reach it. An instance without a stain or style, or one whose paint does not change, is left as
/// it is. Returns whether it changed.
fn recolor_keeping_amount(d: &mut Document, id: NodeId, fill: Option<(Paint, f64)>, to: &Paint, t: f64) -> bool {
    use vectorcraft_doc::blend::lerp_paint;
    let Some((own, _)) = fill.filter(|(_, o)| *o > 0.0) else { return false };
    let t = t.clamp(0.0, 1.0) as f32;
    let mut paint = lerp_paint(&own, to, t);
    // `lerp_paint` switches such a pair halfway, so just below half it still gives `own`.
    if paint == own && t > 0.0 && lerp_paint(&own, to, 0.49) == own {
        paint = to.clone();
    }
    if paint == own {
        return false;
    }
    let Some(f) = d.node_mut(id).and_then(|n| n.appearance.fill_mut()) else { return false };
    f.paint = paint;
    true
}

/// Bring each of `ids` one place forward among its siblings past a sibling that is not one of them
/// (`back`: one place backward). Ones already in front of (behind) every other sibling stay, and
/// so do the ruler guides above a layer's art. Returns how
/// many moved.
fn restack(d: &mut Document, ids: &std::collections::HashSet<NodeId>, back: bool) -> Result<usize> {
    let parents: std::collections::BTreeSet<Option<NodeId>> = ids.iter().map(|id| d.parent_of(*id)).collect();
    let mut moved = 0;
    for par in parents {
        let ch = d.children_mut(par)?;
        let len = Node::guide_run_start(ch);
        if len <= 1 {
            continue;
        }
        let picked = |n: &Arc<Node>| ids.contains(&n.id);
        if back {
            for i in 1..len {
                if picked(&ch[i]) && !picked(&ch[i - 1]) {
                    ch.swap(i - 1, i);
                    moved += 1;
                }
            }
        } else {
            for i in (0..len - 1).rev() {
                if picked(&ch[i]) && !picked(&ch[i + 1]) {
                    ch.swap(i, i + 1);
                    moved += 1;
                }
            }
        }
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use vectorcraft_flatten::symbols::expand_drawn_instance;

    use super::*;

    /// The art stored for an instance in perspective has no mark that a document does not save: the
    /// Pathfinder effect of a path in pieces stays only to combine the faces of its 3D effect.
    #[test]
    fn a_drawn_instance_is_stored_as_it_draws_after_the_file_is_opened_again() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let mut look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        look.items[0].effects_mut().push(effect("distort.transform", json!({"moveH": 5, "strokes": true})));
        look.effects = vec![effect("threeD.extrude", json!({"depth": 5})), effect("pathfinder.add", json!({}))];
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(-5.0, -5.0, 5.0, 5.0));
        let art = Node::group(NodeId(900), vec![Arc::new(Node::path(NodeId(901), square, look))]);

        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { name: "Raised".into(), dynamic: false, art: Arc::new(art) });
        let id = doc.alloc_id();
        let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Raised".into(), xf: Affine::IDENTITY });
        instance.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment {
            projection: Some([1.0, 0.0, 50.0, 0.0, 1.0, 50.0, 0.001, 0.0, 1.0]),
            ..Default::default()
        }));
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, instance).unwrap();

        assert_eq!(expand_drawn_instance(&mut doc, id, &mut 1_000, None).unwrap(), Some(true));
        let mut combining = 0;
        doc.node(id).unwrap().walk(&mut |n| {
            assert!(!n.extras().object_pieces, "{n:?}");
            combining += usize::from(n.appearance.effects.iter().any(|e| e.id == "pathfinder.add"));
        });
        assert_eq!(combining, 1);
    }

    /// The art drawn for an instance keeps its connector attached where the ports of the drawn shapes
    /// are at the connector's ends, including in each copy made by the instance's Transform effect.
    #[test]
    fn a_drawn_instance_keeps_the_attachments_its_connector_still_meets() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};

        let look = || vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        // The affine projection runs the instance's own effect without moving the ports off the wire.
        for (projection, copied) in [(None, false), (Some(0.001), false), (Some(0.0), true)] {
            let mut d = Document::new(200.0, 200.0);
            let mut square = |at: f64, name: &str| {
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(at, at, at + 20.0, at + 20.0)), look());
                n.name = Some(name.into());
                n
            };
            let (first, second) = (square(0.0, "First"), square(60.0, "Second"));
            let line = Route::Elbow.path(Point::new(20.0, 10.0), Point::new(60.0, 70.0), Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0));
            let mut wire = Node::path(d.alloc_id(), line, vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            wire.extras_mut().connector = Some(Connector {
                route: Route::Elbow,
                start: Some(Binding { object: first.id, port: Port::Right }),
                end: Some(Binding { object: second.id, port: Port::Left }),
                keep_copied_route: false,
            });
            let art = Node::group(d.alloc_id(), [first, second, wire].into_iter().map(Arc::new).collect());
            d.symbols.push(Symbol { name: "Joined".into(), art: Arc::new(art), dynamic: false });
            let id = d.alloc_id();
            let xf = if copied { Affine::IDENTITY } else { craft_geom::rotate_deg(30.0) };
            let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Joined".into(), xf });
            if let Some(depth) = projection {
                instance.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment {
                    projection: Some([1.0, 0.0, 50.0, 0.0, 1.0, 50.0, depth, 0.0, 1.0]),
                    ..Default::default()
                }));
            } else {
                instance.appearance = look().into();
                let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
                instance.appearance.items.first_mut().unwrap().effects_mut().push(moved);
            }
            if copied {
                instance.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: json!({"moveH": 100, "copies": 1}),
                    visible: true,
                });
            }
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, instance).unwrap();

            assert_eq!(expand_drawn_instance(&mut d, id, &mut 1_000, None).unwrap(), Some(true));

            let art = d.node(id).unwrap();
            let groups: Vec<&Node> = if copied {
                let children = art.children().unwrap();
                assert_eq!(children.len(), 2);
                children.iter().map(Arc::as_ref).collect()
            } else {
                vec![art]
            };
            let stays_attached = projection.is_none() || copied;
            for group in groups {
                assert_drawn_connector(group, stays_attached);
            }
        }
    }

    fn assert_drawn_connector(group: &Node, stays_attached: bool) {
        let mut found = vec![];
        let mut squares = [None, None];
        group.walk(&mut |n| {
            found.extend(n.extras().connector);
            match n.name.as_deref() {
                Some("First") => assert!(squares[0].replace(n.id).is_none()),
                Some("Second") => assert!(squares[1].replace(n.id).is_none()),
                _ => {}
            }
        });
        let [connector] = found[..] else { panic!("one connector in the drawn art: {found:?}") };
        assert!(squares.iter().all(Option::is_some));
        let attached = [connector.start, connector.end].map(|end| end.map(|b| b.object));
        assert_eq!(attached, if stays_attached { squares } else { [None, None] });
        assert_eq!(connector.keep_copied_route, stays_attached);
    }

    #[test]
    fn over_budget_placement_skips_later_cost_estimates() {
        let limit = MAX_EXPAND_NODES as u64;
        let visited = std::cell::Cell::new(0);
        assert!(!expansion_fits([limit - 1, 2, 1].into_iter().inspect(|_| visited.set(visited.get() + 1))));
        assert_eq!(visited.get(), 2);
        assert!(expansion_fits([limit - 1, 1, 0].into_iter()));
    }

    /// Delete Symbol counts the art it makes on the layers and in stored art together: here one
    /// instance on a layer and one in a pattern tile.
    #[test]
    fn deleting_a_symbol_counts_layer_and_stored_art_together() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let inst = s.execute("symbol.new", &json!({"name": "Dot", "ids": [r["id"]]})).unwrap();
        s.execute("object.pattern.make", &json!({"ids": [inst["id"]], "edit": false})).unwrap();
        let d = &s.doc().unwrap().doc;
        let mut costs = vec![];
        d.walk(|n| costs.extend(Some(expanded_bound(d, n)).filter(|c| *c > 0)));
        let names = ["Dot".to_string()];
        each_stored_art(d, &names, &mut |n| n.walk(&mut |c| costs.extend(Some(expanded_bound(d, c)).filter(|c| *c > 0))));
        assert_eq!(costs.len(), 2, "one instance on the layer, one in the tile");
        let both: u64 = costs.iter().sum();
        let delete = |left| take_instances(&mut Document::clone(d), &names, true, left, &mut StoredWraps::new(), "symbol.delete", &mut vec![]);
        delete(both).unwrap();
        let err = delete(both - 1).unwrap_err();
        assert!(err.to_string().contains("Too many pieces"), "{err}");
    }

    /// Break Link and Delete Symbol count the steps drawn for a blend that takes an effect of the instance. The
    /// estimate for the instance counts the blend and its two squares.
    #[test]
    fn expanding_an_instance_counts_the_art_drawn_for_a_blend() {
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

        let look = || vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut d = Document::new(200.0, 200.0);
        let keys = [0.0, 100.0].map(|x| {
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 20.0, 20.0));
            Arc::new(Node::path(d.alloc_id(), square, look()))
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(5), ..BlendSpec::default() });
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
        d.symbols.push(Symbol { name: "Steps".into(), art: Arc::new(blend), dynamic: false });
        let id = d.alloc_id();
        let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Steps".into(), xf: Affine::IDENTITY });
        instance.appearance = look().into();
        let offset = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
        instance.appearance.items[0].effects_mut().push(offset);
        let estimate = expanded_bound(&d, &instance);

        let (layer, card) = (d.layers[0].id, Node::group(d.alloc_id(), vec![Arc::new(instance.clone())]));
        let (mut on_layer, mut stored) = (d.clone(), d);
        on_layer.insert(Some(layer), 0, instance).unwrap();
        stored.symbols.push(Symbol { name: "Card".into(), art: Arc::new(card), dynamic: false });
        let unlink = |mut left: u64| {
            let mut d = on_layer.clone();
            let made = break_links_within(&mut d, &[id], None, &mut left, "symbol.breakLink")?;
            Ok::<_, EngineError>((d.node(made[0].1).unwrap().count_with_masks() as u64, left))
        };
        let names = ["Steps".to_string()];
        let delete = |left| take_instances(&mut stored.clone(), &names, true, left, &mut StoredWraps::new(), "symbol.delete", &mut vec![]);

        let (objects, left) = unlink(1_000).unwrap();
        assert!(objects > estimate, "{objects} objects, {estimate} estimated");
        assert_eq!(left, 1_000 - objects);
        assert_eq!(unlink(objects).unwrap(), (objects, 0));
        delete(objects).unwrap();
        for err in [unlink(objects - 1).unwrap_err(), delete(objects - 1).unwrap_err()] {
            assert!(err.to_string().contains("Too many pieces"), "{err}");
        }
    }

    const NEAR: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: 6.0, invert: false };

    /// Black triangles, `count` of them in one path.
    fn triangles(d: &mut Document, count: usize) -> Node {
        let triangle = |i: usize| {
            let corners = [(0.0, 20.0), (4.0, 20.0), (2.0, 24.0)].map(|(x, y)| Point::new(x + i as f64 * 5.0, y));
            craft_geom::SubPath::polyline(&corners, true)
        };
        let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(d.alloc_id(), craft_geom::PathData::new((0..count).map(triangle).collect()), look)
    }

    /// A session, and area type that is not in its document.
    fn session_and_area_type() -> (Session, Node) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = json!({"x": 0, "y": 0, "text": "word ".repeat(40), "size": 12, "area": {"width": 200, "height": 200}});
        let id = NodeId(s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap());
        let text = s.edit("Take", |d, _| Ok(Arc::unwrap_or_clone(d.remove(id)?))).unwrap();
        (s, text)
    }

    /// The kinds of stored art that [`type_under_instances`] fills.
    const STORED: usize = 6;

    /// A document with area type under an instance of symbol Dot in the art of a symbol, a graph design, a
    /// pattern tile and a brush, and in an opacity mask on a layer and one in a symbol. The type is wrapped
    /// around the box of the instance. Dot has three triangles.
    fn type_under_instances() -> Session {
        let (mut s, text) = session_and_area_type();
        s.edit("Store", |d, _| {
            let dot = triangles(d, 3);
            let arts: [Arc<Node>; STORED] = std::array::from_fn(|_| {
                let mut text = text.clone();
                text.id = d.alloc_id();
                let mut over = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
                over.extras_mut().wrap = Some(NEAR);
                let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(text), Arc::new(over)]));
                vectorcraft_doc::text::resolve_symbol_wrap(&art, true, |_| ()).unwrap()
            });
            let [held, design, tile, brushed, on_layer, in_symbol] = arts;
            let [on_layer, in_symbol] = [on_layer, in_symbol].map(|art| {
                let mut masked = triangles(d, 1);
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Arc::unwrap_or_clone(art), true)));
                masked
            });
            for (name, art) in [("Dot", Arc::new(dot)), ("Holder", held), ("Masked", Arc::new(in_symbol))] {
                d.symbols.push(Symbol { name: name.into(), dynamic: false, art });
            }
            d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Column".into(), art: design });
            d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", tile.children().unwrap().clone()));
            let art = brush::ArtBrush { art: Arc::unwrap_or_clone(brushed), ..Default::default() };
            let stroke = brush::Brush { name: "Stroke".into(), kind: brush::BrushKind::Art(art) };
            d.unknown.insert(brush::DOC_KEY.into(), json!([stroke]));
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, on_layer)?;
            Ok(())
        })
        .unwrap();
        s
    }

    /// For each area type in the stored art of `s`, the number of outlines in each shape it wraps around.
    fn stored_shapes(s: &Session) -> Vec<Vec<usize>> {
        let mut found = vec![];
        each_stored_art(&s.doc().unwrap().doc, &[], &mut |n| {
            vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
                if let NodeKind::Text(t) = &m.kind {
                    found.push(t.wrap.iter().map(|shape| shape.path.subpaths.len()).collect());
                }
            });
        });
        found
    }

    /// Area type in every kind of stored art wraps around the art that Delete Symbol puts in place of an
    /// instance there, and around nothing when the instance goes. Undo puts the earlier shapes back.
    #[test]
    fn deleting_a_symbol_wraps_the_type_in_stored_art_again() {
        for (expand, shapes) in [(true, vec![3_usize]), (false, vec![])] {
            let mut s = type_under_instances();
            let around_boxes = vec![vec![1_usize]; STORED];
            assert_eq!(stored_shapes(&s), around_boxes);
            let reply = s.execute("symbol.delete", &json!({"name": "Dot", "expandInstances": expand})).unwrap();
            assert_eq!(reply, Value::Null, "expand {expand}");
            assert_eq!(stored_shapes(&s), vec![shapes; STORED], "expand {expand}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(stored_shapes(&s), around_boxes, "expand {expand}");
        }
    }

    /// Area type in every kind of stored art, the opacity mask of a brush's art included, wraps around an
    /// instance there at the size that Redefine Symbol gives it.
    #[test]
    fn redefining_a_symbol_wraps_the_type_in_stored_art_again() {
        let mut s = type_under_instances();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let big = s
            .edit("Mask", |d, _| {
                let library = d.unknown[brush::DOC_KEY].as_array().unwrap().clone();
                let stroke = brush::Brush::from_json(library[0].clone()).unwrap();
                let mut masked = triangles(d, 1);
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(stroke.art()[0].clone(), true)));
                let kind = brush::BrushKind::Scatter(brush::Scatter { art: masked, ..Default::default() });
                let spray = brush::Brush { name: "Spray".into(), kind };
                d.unknown.insert(brush::DOC_KEY.into(), json!([stroke, spray]));
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 300.0, 450.0, 450.0));
                let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let big = Node::path(d.alloc_id(), square, look);
                let id = big.id;
                d.insert(Some(layer), 0, big)?;
                Ok(id)
            })
            .unwrap();
        // The size of the shape that each area type wraps around.
        let sizes = |s: &Session| {
            let mut found = vec![];
            each_stored_art(&s.doc().unwrap().doc, &[], &mut |n| {
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
                    if let NodeKind::Text(t) = &m.kind {
                        assert_eq!(t.wrap.len(), 1);
                        found.push(t.wrap[0].path.bounds().unwrap().size());
                    }
                });
            });
            found
        };
        let was = sizes(&s);
        assert_eq!(was.len(), STORED + 1);
        let old = natural_size(&s.doc().unwrap().doc, "Dot");
        s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
        let now = sizes(&s);
        assert_eq!(now.len(), STORED + 1);
        for (i, (was, now)) in was.iter().zip(&now).enumerate() {
            let wanted = (was.width * 150.0 / old.0, was.height * 150.0 / old.1);
            assert!((wanted.0 - was.width).abs() > 1.0, "{i}: the symbol has another size");
            assert!((now.width - wanted.0).abs() < 1e-6 && (now.height - wanted.1).abs() < 1e-6, "{i}: {was:?} -> {now:?}");
        }
    }

    /// Past the work limit of an edit, the art that Delete Symbol puts in stored art loses its text wrap
    /// options there, as much of it as needed, and the command warns.
    #[test]
    fn deleting_a_symbol_drops_text_wraps_in_stored_art_past_the_work_limit() {
        let dot = triangles(&mut Document::new(1.0, 1.0), 3);
        // The outline is made once in each art, and copied into its one area type.
        let all = STORED * 2 * (vectorcraft_doc::text::wrap_outline_units(&dot) + 1);
        for (limit, kept) in [(all, STORED), (all - 1, STORED - 1), (0, 0)] {
            let mut s = type_under_instances();
            let reply = {
                let _limit = crate::cmd::textwrap::FitLimit::for_edits(limit);
                s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap()
            };
            let mut shapes = stored_shapes(&s);
            shapes.sort();
            let mut expected = vec![vec![]; STORED - kept];
            expected.extend(vec![vec![3_usize]; kept]);
            assert_eq!(shapes, expected, "{limit}");
            let warning = if kept < STORED { json!(crate::cmd::textwrap_results::WRAPS_DROPPED) } else { Value::Null };
            assert_eq!(reply["warning"], warning, "{limit}");
        }
    }

    /// Delete Symbol of a symbol and the one nested in it wraps type in stored art again once, around the art
    /// that is there in the end: it fits a limit with room for that alone. Another instance that expands
    /// later than the wrap object does not keep the type from following it.
    #[test]
    fn deleting_nested_symbols_wraps_the_type_in_stored_art_once() {
        let dot = triangles(&mut Document::new(1.0, 1.0), 3);
        let once = 2 * (vectorcraft_doc::text::wrap_outline_units(&dot) + 1);
        for (wrapped, plain) in [("Outer", None), ("Dot", Some("Outer"))] {
            let (mut s, text) = session_and_area_type();
            s.edit("Store", |d, _| {
                let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
                let nested = instance("Dot");
                let mut over = instance(wrapped);
                over.extras_mut().wrap = Some(NEAR);
                let members = [text, over].into_iter().chain(plain.map(instance)).map(Arc::new).collect();
                let holder = Node::group(d.alloc_id(), members);
                for (name, art) in [("Dot", dot.clone()), ("Outer", nested), ("Holder", holder)] {
                    d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
                }
                Ok(())
            })
            .unwrap();
            let reply = {
                let _limit = crate::cmd::textwrap::FitLimit::for_edits(once);
                s.execute("symbol.delete", &json!({"names": ["Outer", "Dot"]})).unwrap()
            };
            assert_eq!(reply, Value::Null, "{wrapped}");
            assert_eq!(stored_shapes(&s), [vec![3_usize]], "{wrapped}");
        }
    }

    /// While a pattern is edited, the type in its stored tile and in the tile that Cancel puts back both wrap
    /// around the art of an instance that expands in an earlier round than another one there.
    #[test]
    fn deleting_nested_symbols_wraps_the_type_in_the_tile_that_cancel_puts_back() {
        let (_, mut text) = session_and_area_type();
        let mut d = Document::new(600.0, 600.0);
        text.id = d.alloc_id();
        let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let (nested, mut over, plain) = (instance("Dot"), instance("Dot"), instance("Outer"));
        over.extras_mut().wrap = Some(NEAR);
        let dot = triangles(&mut d, 3);
        for (name, art) in [("Dot", dot), ("Outer", nested)] {
            d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        let tile = vectorcraft_doc::PatternDef::new("Tile", [text, over, plain].map(Arc::new).to_vec());
        d.patterns = vec![tile.clone()];
        d.pattern_edit = Some(vectorcraft_doc::PatternEdit { pattern: "Tile".into(), layer: d.layers[0].id, original: Some(tile) });
        let names = ["Outer", "Dot"].map(String::from);
        take_instances(&mut d, &names, true, 100, &mut StoredWraps::new(), "symbol.delete", &mut vec![]).unwrap();
        let original = d.pattern_edit.unwrap().original.unwrap();
        for tile in [&d.patterns[0], &original] {
            let NodeKind::Text(t) = &tile.art[0].kind else { panic!("area type") };
            let shapes: Vec<usize> = t.wrap.iter().map(|shape| shape.path.subpaths.len()).collect();
            assert_eq!(shapes, [3]);
        }
    }

    /// The mask of an instance on a layer goes to the art that takes the instance's place. Area type in the mask
    /// wraps around the art of an instance that expands in an earlier round than another one there.
    #[test]
    fn deleting_nested_symbols_wraps_the_type_in_an_instance_mask() {
        let (_, mut text) = session_and_area_type();
        let mut d = Document::new(600.0, 600.0);
        text.id = d.alloc_id();
        let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let (nested, mut over, plain, mut masked) = (instance("Dot"), instance("Dot"), instance("Outer"), instance("Outer"));
        over.extras_mut().wrap = Some(NEAR);
        let dot = triangles(&mut d, 3);
        for (name, art) in [("Dot", dot), ("Outer", nested)] {
            d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        let mask = Node::group(d.alloc_id(), [text, over, plain].map(Arc::new).to_vec());
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        d.insert(Some(d.layers[0].id), 0, masked).unwrap();

        let names = ["Outer", "Dot"].map(String::from);
        take_instances(&mut d, &names, true, 100, &mut StoredWraps::new(), "symbol.delete", &mut vec![]).unwrap();
        let owner = &d.layers[0].children().unwrap()[0];
        let mask = owner.extras().mask.as_ref().unwrap();
        let NodeKind::Text(t) = &mask.art.children().unwrap()[0].kind else { panic!("area type") };
        let shapes: Vec<usize> = t.wrap.iter().map(|shape| shape.path.subpaths.len()).collect();
        assert_eq!(shapes, [3]);
    }

    /// Area type in both stored brushes wraps around the art from the earlier round, even when the
    /// two brushes share node IDs.
    #[test]
    fn deleting_nested_symbols_wraps_the_type_in_duplicate_brush_art() {
        let (_, mut text) = session_and_area_type();
        let mut d = Document::new(600.0, 600.0);
        text.id = d.alloc_id();
        let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let (nested, mut over, plain) = (instance("Dot"), instance("Dot"), instance("Outer"));
        over.extras_mut().wrap = Some(NEAR);
        let dot = triangles(&mut d, 3);
        for (name, art) in [("Dot", dot), ("Outer", nested)] {
            d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        let art = Node::group(d.alloc_id(), [text, over, plain].map(Arc::new).to_vec());
        let stroke = brush::Brush { name: "Stroke".into(), kind: brush::BrushKind::Art(brush::ArtBrush { art, ..Default::default() }) };
        let mut copy = stroke.clone();
        copy.name = "Stroke Copy".into();
        d.unknown.insert(brush::DOC_KEY.into(), json!([stroke, copy]));

        let names = ["Outer", "Dot"].map(String::from);
        take_instances(&mut d, &names, true, 100, &mut StoredWraps::new(), "symbol.delete", &mut vec![]).unwrap();
        let brushes = stored_brushes(&d);
        assert_eq!(brushes.len(), 2);
        for brush in brushes {
            let brush::BrushKind::Art(art) = &brush.kind else { panic!("art brush") };
            let NodeKind::Text(t) = &art.art.children().unwrap()[0].kind else { panic!("area type") };
            let shapes: Vec<usize> = t.wrap.iter().map(|shape| shape.path.subpaths.len()).collect();
            assert_eq!(shapes, [3], "{}", brush.name);
        }
    }

    /// Two stored brushes with the same node IDs hold a group with text wrap options, and one group has more art
    /// besides its instance. Past the work limit each group is compared with what it was in its own brush, so both
    /// have grown and both lose the options.
    #[test]
    fn deleting_nested_symbols_fits_each_brush_to_the_art_it_had() {
        let (_, mut text) = session_and_area_type();
        let mut d = Document::new(600.0, 600.0);
        text.id = d.alloc_id();
        let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let (nested, inside, plain) = (instance("Dot"), instance("Dot"), instance("Outer"));
        let (dot, more) = (triangles(&mut d, 3), triangles(&mut d, 30));
        for (name, art) in [("Dot", dot), ("Outer", nested)] {
            d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        let (group, root) = (d.alloc_id(), d.alloc_id());
        let stroke = |name: &str, members: Vec<Node>| {
            let mut wrapped = Node::group(group, members.into_iter().map(Arc::new).collect());
            wrapped.extras_mut().wrap = Some(NEAR);
            let art = Node::group(root, [text.clone(), wrapped, plain.clone()].map(Arc::new).to_vec());
            brush::Brush { name: name.into(), kind: brush::BrushKind::Art(brush::ArtBrush { art, ..Default::default() }) }
        };
        let library = [stroke("Small", vec![inside.clone()]), stroke("Large", vec![inside, more])];
        d.unknown.insert(brush::DOC_KEY.into(), json!(library));

        let names = ["Outer", "Dot"].map(String::from);
        {
            let _limit = crate::cmd::textwrap::FitLimit::for_edits(0);
            take_instances(&mut d, &names, true, 100, &mut StoredWraps::new(), "symbol.delete", &mut vec![]).unwrap();
        }
        let brushes = stored_brushes(&d);
        assert_eq!(brushes.len(), 2);
        for brush in brushes {
            let brush::BrushKind::Art(art) = &brush.kind else { panic!("art brush") };
            assert_eq!(art.art.children().unwrap()[1].extras().wrap, None, "{}", brush.name);
        }
    }

    /// Stored art whose wrap object loses its options has type without wrap shapes, also when the type has the next
    /// ID that the document gives out, or the largest ID there is.
    #[test]
    fn dropping_wrap_options_clears_brush_type_shapes_at_any_id() {
        for last in [false, true] {
            let (_, mut text) = session_and_area_type();
            let mut d = Document::new(600.0, 600.0);
            let mut over = triangles(&mut d, 1);
            let mut replacement = triangles(&mut d, 3);
            let root = d.alloc_id();
            text.id = NodeId(if last { u64::MAX } else { d.peek_next_id() });
            over.extras_mut().wrap = Some(NEAR);
            replacement.extras_mut().wrap = Some(NEAR);
            replacement.id = over.id;
            let made = [replacement.id];
            let before = Arc::new(Node::group(root, [text, over].map(Arc::new).to_vec()));
            let before = vectorcraft_doc::text::resolve_symbol_wrap(&before, true, |_| ()).unwrap();
            let mut brush = brush::ArtBrush { art: (*before).clone(), ..Default::default() };
            brush.art.children_mut().unwrap()[1] = Arc::new(replacement);

            let _limit = crate::cmd::textwrap::FitLimit::for_edits(0);
            let art = settle_stored_wraps(&d, &before, Arc::new(brush.art), &made, &mut WrapRefreshBudget::new());
            let children = art.children().unwrap();
            assert_eq!(children[1].extras().wrap, None, "last {last}");
            let NodeKind::Text(t) = &children[0].kind else { panic!("area type") };
            assert!(t.wrap.is_empty(), "last {last}");
        }
    }

    /// The fill of a group with text wrap options in stored art becomes paths, which add to the group's outline.
    /// The instance there is a key of a blend, whose outline is a box. Past the work limit the group loses the options.
    #[test]
    fn deleting_a_symbol_drops_the_wrap_of_a_group_that_its_own_fill_enlarges() {
        use vectorcraft_doc::{live::BlendSpec, text::wrap_outline_units};

        let (mut s, text) = session_and_area_type();
        s.edit("Store", |d, _| {
            let dot = triangles(d, 3);
            let first = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
            let keys = [first, triangles(d, 1)].map(Arc::new).to_vec();
            let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(BlendSpec::default()) });
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
            group.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            group.extras_mut().wrap = Some(NEAR);
            let holder = Node::group(d.alloc_id(), [text, group].map(Arc::new).to_vec());
            for (name, art) in [("Dot", dot), ("Holder", holder)] {
                d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
            }
            Ok(())
        })
        .unwrap();
        let group = |s: &Session| Arc::clone(&s.doc().unwrap().doc.symbol("Holder").unwrap().art.children().unwrap()[1]);
        let before = group(&s);
        let reply = {
            let _limit = crate::cmd::textwrap::FitLimit::for_edits(0);
            s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap()
        };
        let after = group(&s);
        assert!(after.appearance.items.is_empty(), "the fill is paths now");
        assert!(wrap_outline_units(&after) > wrap_outline_units(&before));
        assert_eq!(after.extras().wrap, None);
        assert_eq!(stored_shapes(&s), [Vec::<usize>::new()]);
        assert_eq!(reply["warning"], json!(crate::cmd::textwrap_results::WRAPS_DROPPED));
    }

    /// The work of wrapping the type of Card ([`session_with_card`]) around the art of Dot, and around the
    /// instance of Star.
    fn card_wrap_work() -> [usize; 2] {
        let mut plain = Document::new(1.0, 1.0);
        let dot = triangles(&mut plain, 3);
        let star = Node::new(plain.alloc_id(), NodeKind::SymbolInstance { symbol: "Star".into(), xf: Affine::IDENTITY });
        // Each outline is made once, and copied into the one area type.
        [&dot, &star].map(|n| 2 * (vectorcraft_doc::text::wrap_outline_units(n) + 1))
    }

    /// A session with dynamic symbol Card, whose area type is under an instance of Dot with the options
    /// `dot_wrap` and one of Star with options. Each of `shown` instances of Card shows a symbol of its own in
    /// place of Star. When `masked`, an opacity mask in Card has type that wraps around another instance of Dot.
    /// Dot has `outlines` outlines.
    fn session_with_card(dot_wrap: Option<vectorcraft_doc::TextWrap>, masked: bool, outlines: usize, shown: usize) -> Session {
        let (mut s, text) = session_and_area_type();
        let instances = s
            .edit("Store", |d, _| {
                let mut nested = |symbol: &str, wrap: Option<vectorcraft_doc::TextWrap>| {
                    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
                    n.extras_mut().wrap = wrap;
                    n
                };
                let (dot, star, dot_in_mask) = (nested("Dot", dot_wrap), nested("Star", Some(NEAR)), nested("Dot", Some(NEAR)));
                let mut members = [text.clone(), dot, star].map(Arc::new).to_vec();
                if masked {
                    let mut words = text;
                    words.id = d.alloc_id();
                    let art = Arc::new(Node::group(d.alloc_id(), [words, dot_in_mask].map(Arc::new).to_vec()));
                    let art = vectorcraft_doc::text::resolve_symbol_wrap(&art, true, |_| ()).unwrap();
                    let mut behind = triangles(d, 1);
                    behind.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Arc::unwrap_or_clone(art), true)));
                    members.push(Arc::new(behind));
                }
                let card = Arc::new(Node::group(d.alloc_id(), members));
                let card = vectorcraft_doc::text::resolve_symbol_wrap(&card, true, |_| ()).unwrap();
                d.symbols.push(Symbol { name: "Card".into(), dynamic: true, art: card });
                let own = (0..shown).map(|i| (format!("Shape {i}"), 1));
                for (name, count) in [("Dot".to_string(), outlines), ("Star".to_string(), 1)].into_iter().chain(own) {
                    let art = Arc::new(triangles(d, count));
                    d.symbols.push(Symbol { name, dynamic: false, art });
                }
                let layer = d.layers[0].id;
                let mut instances = vec![];
                for _ in 0..shown {
                    let id = d.alloc_id();
                    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY }))?;
                    instances.push(id);
                }
                Ok(instances)
            })
            .unwrap();
        for (i, id) in instances.into_iter().enumerate() {
            s.execute("symbol.replace", &json!({"name": format!("Shape {i}"), "ids": [id.0], "path": [2]})).unwrap();
        }
        s
    }

    /// The number of wrap objects in Card and in each of its variants, and the sorted outline counts of the
    /// shapes of the type there. Card is first, and the variants are sorted.
    fn card_type(s: &Session) -> Vec<(usize, Vec<usize>)> {
        let mut found: Vec<(usize, Vec<usize>)> = vec![];
        for sym in &s.doc().unwrap().doc.symbols {
            let members = sym.art.children().map_or(&[][..], Vec::as_slice);
            let Some(NodeKind::Text(t)) = members.first().map(|n| &n.kind) else { continue };
            let mut shapes: Vec<usize> = t.wrap.iter().map(|shape| shape.path.subpaths.len()).collect();
            shapes.sort();
            found.push((members.iter().filter(|n| n.extras().wrap.is_some()).count(), shapes));
        }
        found[1..].sort();
        found
    }

    /// Delete Symbol of Dot while Card is edited gives the variants of Card what they get outside symbol
    /// editing. The type in each wraps again while the limit has room for it, and keeps its shapes with a
    /// warning after that. It takes no work when Dot has no text wrap options. The work for the variants does not
    /// refuse the command, and does not take options off the art on the editing layer. When an opacity mask of
    /// Card loses its options at the limit, the type outside the mask stays as it is without any work.
    #[test]
    fn deleting_a_nested_symbol_while_its_symbol_is_edited_wraps_the_type_of_the_variants() {
        use crate::cmd::{textwrap::KEPT_SHAPES, textwrap_results::WRAPS_DROPPED};

        let [around_dot, around_star] = card_wrap_work();
        let around_both = around_dot + around_star;
        let wrapped = (2_usize, vec![1_usize, 3]);
        let mut one_kept = vec![wrapped.clone(); 9];
        one_kept[1] = (2, vec![1, 1]);
        for (dot_wrap, masked, outlines, shown, limit, expected, warnings) in [
            (Some(NEAR), false, 3, 2, vectorcraft_doc::text::MAX_WRAP_WORK, vec![wrapped; 3], Value::Null),
            (Some(NEAR), false, 3, 8, 7 * around_both, one_kept, json!([KEPT_SHAPES])),
            (Some(NEAR), false, 3, 2, 7 * around_star, vec![(1, vec![1]); 3], json!([WRAPS_DROPPED])),
            (None, false, 3, 8, 7 * around_star, vec![(1, vec![1]); 9], Value::Null),
            (None, true, 12, 8, 7 * around_star, vec![(1, vec![1]); 9], json!([WRAPS_DROPPED])),
        ] {
            let mut s = session_with_card(dot_wrap, masked, outlines, shown);
            s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
            let reply = {
                let _limit = crate::cmd::textwrap::FitLimit::for_edits(limit);
                s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap_or_else(|e| panic!("{limit}, {shown} shown, {dot_wrap:?}: {e}"))
            };
            assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "{limit}");
            assert_eq!(card_type(&s), expected, "{limit}");
            assert_eq!(reply["warningDetails"], warnings, "{limit}");
        }
    }

    /// Two instances of dynamic symbol Card show another symbol in place of Star ([`session_with_card`]). The
    /// type in their art has as many wrap objects with options as the type in Card has. When wrapping it again
    /// is too much work, it keeps its shapes. When Dot has no options there, that type stays as it is without
    /// any work, also when an opacity mask in Card has type to wrap again, which each variant takes from Card.
    #[test]
    fn deleting_a_symbol_gives_replaced_nested_symbols_the_wraps_of_their_base_symbol() {
        use crate::cmd::{textwrap::KEPT_SHAPES, textwrap_results::WRAPS_DROPPED};
        use vectorcraft_doc::text::MAX_WRAP_WORK;

        let [around_dot, around_star] = card_wrap_work();
        let around_both = around_dot + around_star;
        let wrapped = vec![1_usize, 3];
        for (dot_wrap, masked, limit, expected, warnings) in [
            (Some(NEAR), false, MAX_WRAP_WORK, vec![(2_usize, wrapped.clone()); 3], Value::Null),
            (Some(NEAR), false, around_both + 2 * around_star, vec![(2, wrapped), (2, vec![1, 1]), (2, vec![1, 1])], json!([KEPT_SHAPES])),
            (Some(NEAR), false, around_both - 1, vec![(1, vec![1]); 3], json!([WRAPS_DROPPED])),
            (None, false, 0, vec![(1, vec![1]); 3], Value::Null),
            (None, true, around_dot, vec![(1, vec![1]); 3], Value::Null),
        ] {
            let mut s = session_with_card(dot_wrap, masked, 3, 2);
            let reply = {
                let _limit = crate::cmd::textwrap::FitLimit::for_edits(limit);
                s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap()
            };
            assert_eq!(card_type(&s), expected, "{limit}");
            assert_eq!(reply["warningDetails"], warnings, "{limit}");
            let members = s.doc().unwrap().doc.symbols.iter().flat_map(|sym| sym.art.children().into_iter().flatten());
            let mut in_masks: Vec<usize> = vec![];
            for mask in members.filter_map(|n| n.extras().mask.as_deref()) {
                let NodeKind::Text(t) = &mask.art.children().unwrap()[0].kind else { panic!("area type") };
                in_masks.extend(t.wrap.iter().map(|shape| shape.path.subpaths.len()));
            }
            assert_eq!(in_masks, if masked { vec![3, 3, 3] } else { vec![] }, "{limit}");
        }
    }

    /// Area type that Delete Symbol puts under a wrap object of another symbol wraps around it. When that is
    /// too much work, the object keeps its options, the type has the shapes it had, and the command warns.
    #[test]
    fn deleting_a_symbol_of_area_type_keeps_the_wrap_object_above_it() {
        let most = vectorcraft_doc::text::MAX_WRAP_WORK;
        for (limit, shapes, warning) in [(most, vec![2_usize], Value::Null), (0, vec![], json!(crate::cmd::textwrap::KEPT_SHAPES))] {
            let (mut s, text) = session_and_area_type();
            s.edit("Store", |d, _| {
                let under = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Words".into(), xf: Affine::IDENTITY });
                let mut over = triangles(d, 2);
                over.extras_mut().wrap = Some(NEAR);
                let holder = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(under), Arc::new(over)]));
                d.symbols.push(Symbol { name: "Words".into(), dynamic: false, art: Arc::new(text) });
                d.symbols.push(Symbol { name: "Holder".into(), dynamic: false, art: holder });
                Ok(())
            })
            .unwrap();
            let reply = {
                let _limit = crate::cmd::textwrap::FitLimit::for_edits(limit);
                s.execute("symbol.delete", &json!({"name": "Words"})).unwrap()
            };
            assert_eq!(reply["warning"], warning, "{limit}");
            assert_eq!(stored_shapes(&s), [shapes], "{limit}");
            let holder = &s.doc().unwrap().doc.symbols.iter().find(|sym| sym.name == "Holder").unwrap().art;
            assert_eq!(holder.children().unwrap()[1].extras().wrap, Some(NEAR), "{limit}");
        }
    }

    fn instance(id: u64) -> Arc<Node> {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY }))
    }

    /// An instance with an effect on its fill, whose symbol holds the marked copy of a raised member,
    /// becomes art that keeps the mark in a compound shape, which takes no shape from it, and loses it
    /// in a plain group.
    #[test]
    fn a_drawn_instance_keeps_the_marks_of_raised_copies_in_a_compound_shape() {
        let look = || vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        for (compound, marks) in [(true, 1), (false, 0)] {
            let mut d = Document::new(200.0, 200.0);
            let mut square = |x: f64| {
                let rect = craft_geom::Rect::new(x, 50.0, x + 20.0, 70.0);
                Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(rect), look()))
            };
            let (member, area, copied) = (square(50.0), square(60.0), square(50.0));
            let mut copy = Node::group(d.alloc_id(), vec![area, copied]);
            if let NodeKind::Group { clip, .. } = &mut copy.kind {
                *clip = true;
            }
            copy.extras_mut().raised_copy = true;
            let art = Arc::new(Node::group(d.alloc_id(), vec![member, Arc::new(copy)]));
            d.symbols.push(Symbol { name: "Raised".into(), art, dynamic: false });
            let id = d.alloc_id();
            let mut inst = Node::new(id, NodeKind::SymbolInstance { symbol: "Raised".into(), xf: Affine::IDENTITY });
            inst.appearance = look().into();
            let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
            inst.appearance.items.first_mut().unwrap().effects_mut().push(moved);
            let mut holder = Node::group(d.alloc_id(), vec![Arc::new(inst)]);
            holder.extras_mut().compound_shape = compound;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, holder).unwrap();

            assert_eq!(expand_drawn_instance(&mut d, id, &mut 1_000, None).unwrap(), Some(true));

            let mut found = 0;
            d.node(id).unwrap().walk(&mut |n| found += usize::from(n.extras().raised_copy));
            assert_eq!(found, marks, "in a compound shape: {compound}");
        }
    }

    /// Type runs into each of two disks in a nested symbol, but the disks together have too many anchors to
    /// join. When Delete Symbol expands both symbols, each disk takes the options of the outer instance.
    #[test]
    fn deleting_nested_symbols_gives_each_member_the_options_it_supports() {
        const INTO: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: -5.0, invert: false };

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        s.edit("Store", |d, _| {
            let mut disk = |x: f64| {
                let corner = |a: f64| Point::new(x + 40.0 * a.cos(), 100.0 + 40.0 * a.sin());
                let corners: Vec<Point> = (0..500).map(|i| corner(f64::from(i) / 500.0 * std::f64::consts::TAU)).collect();
                let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let mut n = Node::path(d.alloc_id(), craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&corners, true)]), look);
                n.extras_mut().wrap = Some(NEAR);
                Arc::new(n)
            };
            let disks = vec![disk(100.0), disk(300.0)];
            let inner = Node::group(d.alloc_id(), disks);
            let mut instance = |symbol: &str, wrap| {
                let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
                n.extras_mut().wrap = Some(wrap);
                n
            };
            let (nested, placed) = (instance("Inner", NEAR), instance("Outer", INTO));
            let outer = Node::group(d.alloc_id(), vec![Arc::new(nested)]);
            for (name, art) in [("Inner", inner), ("Outer", outer)] {
                d.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
            }
            d.insert(d.default_layer(), 0, placed).map(drop).map_err(Into::into)
        })
        .unwrap();

        let reply = s.execute("symbol.delete", &json!({"names": ["Outer", "Inner"]})).unwrap();

        let mut wraps = vec![];
        s.doc().unwrap().doc.walk(|n| wraps.extend(n.path_data().map(|_| n.extras().wrap)));
        assert_eq!(wraps, [Some(INTO); 2]);
        assert_eq!(reply["warning"], Value::Null);
    }

    /// The copies that Delete Symbol measures have the art of each instance under the id of the instance, and
    /// as the clipping path that it is. One command makes them of a set number of objects. After that it
    /// makes none.
    #[test]
    fn measured_copies_expand_instances_until_the_objects_run_out() {
        let names = ["Dot".to_string()];
        let mut d = Document::new(100.0, 100.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(-5.0, -5.0, 5.0, 5.0));
        let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        d.symbols.push(Symbol { name: "Dot".into(), dynamic: false, art: Arc::new(Node::path(NodeId(900), square, look)) });
        let mut clip = Arc::unwrap_or_clone(instance(901));
        clip.set_clipping_path(true);
        let mut group = Node::group(NodeId(903), vec![instance(902), Arc::new(clip)]);
        group.set_clips(true);
        // Each instance counts one for its art and one for a possible group around it.
        for (left, copies) in [(3, 0), (4, 1), (9, 2)] {
            let mut settled = Settled { left, ..Settled::new() };
            let mut made = 0;
            while let Some(copy) = settled.of(&d, &group, &names, true) {
                made += 1;
                let found: Vec<_> = copy.children().unwrap().iter().map(|n| (n.id.0, n.path_data().is_some(), n.is_clipping_path())).collect();
                assert_eq!(found, [(902, true, false), (901, true, true)]);
            }
            assert_eq!(made, copies, "{left} objects");
            assert_eq!(settled.left, 0, "{left} objects");
        }
    }

    /// The search for instances looks once at a mask that objects share. With two objects at each of 60 levels
    /// of masks, a look for each object would not end.
    #[test]
    fn instances_are_found_in_nested_shared_masks() {
        for (symbol, found) in [("Dot", true), ("Star", false)] {
            let mut art = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
            for level in 1..=60 {
                let mask = vectorcraft_doc::OpacityMask::new(art, true);
                let masked = [1, 2].map(|i| {
                    let mut n = Node::group(NodeId(level * 10 + i), vec![]);
                    n.extras_mut().mask = Some(Box::new(mask.clone()));
                    Arc::new(n)
                });
                art = Node::group(NodeId(level * 10), masked.to_vec());
            }
            assert_eq!(places_any(&art, &[symbol.to_string()]), found, "{symbol}");
        }
    }

    /// The instances come out in the order a search of the list built so far gives: nested
    /// groups, a group listed twice, a member listed after its group and one listed before it.
    #[test]
    fn instances_in_matches_searching_the_list_so_far() {
        let groups: Vec<Node> = (0..40u64)
            .map(|g| {
                let base = g * 100;
                let mut children: Vec<Arc<Node>> = (0..40).map(|i| instance(base + i)).collect();
                let inner = (40..50).map(|i| instance(base + i)).collect();
                children.insert(20, Arc::new(Node::group(NodeId(base + 90), inner)));
                children.push(Arc::new(Node::group(NodeId(base + 91), vec![])));
                Node::group(NodeId(base + 99), children)
            })
            .collect();
        let early = Node::new(NodeId(1_245), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        let late = Node::new(NodeId(305), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        let nodes: Vec<&Node> = std::iter::once(&early).chain(&groups).chain([&groups[0], &late, &groups[7]]).collect();
        let mut searched = vec![];
        for n in &nodes {
            n.walk(&mut |c| {
                if matches!(c.kind, NodeKind::SymbolInstance { .. }) && !searched.contains(&c.id) {
                    searched.push(c.id);
                }
            });
        }
        let found = instances_in(nodes.iter().copied());
        assert_eq!(found, searched);
        assert_eq!(found.len(), 2_000);
        assert_eq!(found[0], NodeId(1_245));
        assert!(instances_in([]).is_empty());
    }
}
