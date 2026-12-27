use super::dynamic::{fit_overrides, type_id, type_param};
use super::symbolism::{Grid, Mean, Method, Sides, look, mean, method_param, natural_side, record_set_density, spacing, spray_modes, wrap_angle};
use super::{
    Affine, AppearanceItem, Arc, CURRENT_SYMBOL, Color, Document, EngineError, FillLayer, HALF, Node, NodeId, NodeKind, Paint, Point, Result,
    SIZES_KEY, Session, Symbol, SymbolExportType, SymbolNineSlice, SymbolRegistration, Value, Vec2, appearance_owner, art_roots, as_one_art, bad,
    brush, color_param, ids_json, json, name_param, named_ids, number_or, ok, remove_each, roots, selected_roots, separate, set_unknown, str_param,
    switch_or,
};
use crate::cmd::textwrap_results::{note_dropped, warn_dropped, with_dropped};
use crate::cmd::{edit::roots_in_paint_order, textwrap::WrapRefreshBudget};
use vectorcraft_doc::VariantBases;

// ---------- symbols ----------

pub(crate) fn natural_size(d: &Document, name: &str) -> (f64, f64) {
    stored_natural_size(d, name).unwrap_or((2.0 * HALF, 2.0 * HALF))
}

/// The natural size `d` records for symbol `name` (`None` when it records none).
pub(crate) fn stored_natural_size(d: &Document, name: &str) -> Option<(f64, f64)> {
    d.unknown.get(SIZES_KEY).and_then(|m| m.get(name)).and_then(|v| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?)))
}

pub(crate) fn set_natural_size(d: &mut Document, name: &str, size: Option<(f64, f64)>) {
    let m = d.unknown.entry(SIZES_KEY.to_string()).or_insert_with(|| json!({}));
    if let Some(o) = m.as_object_mut() {
        match size {
            Some((w, h)) => o.insert(name.into(), json!([w, h])),
            None => o.remove(name),
        };
    }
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

    /// Inserts instance `n` where this placement puts it. In a clip group or a clipping layer the
    /// clipping path stays at the bottom.
    pub(crate) fn insert(&self, d: &mut Document, n: Node) -> Result<NodeId> {
        let (parent, index) = match (self.behind, self.anchor.and_then(|a| d.position(a))) {
            (false, _) => return Ok(d.insert(self.parent, usize::MAX, n)?),
            (true, Some((par, i, _))) => (par, i),
            (true, None) => (self.parent, 0),
        };
        let floor = usize::from(parent.and_then(|p| d.node(p)).is_some_and(Node::clips));
        Ok(d.insert(parent, index.max(floor), n)?)
    }
}

fn registration_param(p: &Value, cmd: &str) -> Result<Option<SymbolRegistration>> {
    match p.get("registration") {
        None => Ok(None),
        Some(v) => v.as_u64().and_then(SymbolRegistration::from_u64).map(Some).ok_or_else(|| bad(cmd, "registration must be 0..8")),
    }
}

fn export_type_param(p: &Value, cmd: &str) -> Result<Option<SymbolExportType>> {
    match str_param(p, "exportType") {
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

fn instances_of(d: &Document, name: Option<&str>) -> Vec<NodeId> {
    let mut v = vec![];
    d.walk(|n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && name.is_none_or(|x| x == symbol)
        {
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
pub(super) fn art_symbols(n: &Node, out: &mut Vec<String>) {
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
fn remove_symbols(d: &mut Document, names: &std::collections::HashSet<String>) {
    names.iter().for_each(|name| super::variants::forget_symbol(d, name));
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
    let art = d.reid_with_connectors(art);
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
/// the symbols (`document.patch`). Unlike Redefine Symbol, the art stays as it is, without the ruler
/// guides in it, and so do the instances' transforms: they show the new art through them. A new
/// symbol has its natural size unset, so Place puts its art at 100%.
pub(crate) fn set_symbol(d: &mut Document, name: &str, art: &Node) -> std::result::Result<(), String> {
    if d.symbol_edit.as_ref().is_some_and(|e| e.symbol == name) {
        return Err(format!("symbol `{name}` is being edited"));
    }
    let mut art = Arc::new(d.reid_with_connectors(art));
    Document::drop_ruler_guides(&mut art);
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
fn replace_with_instance(d: &mut Document, ids: &[NodeId], name: &str, xf: Affine) -> Result<NodeId> {
    let top = *ids.last().ok_or_else(|| EngineError::Other("nothing selected".into()))?;
    let id = d.alloc_id();
    let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf });
    crate::cmd::textwrap::share_wrap(d, &mut instance, ids);
    if separate(d, ids) {
        return Ok(d.wrap(ids, |_| instance)?);
    }
    let (par, idx, _) = d.position(top).ok_or(EngineError::NoNode(top))?;
    d.insert(par, idx + 1, instance)?;
    for r in ids {
        d.remove(*r)?;
    }
    Ok(id)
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
/// with `keep_art`, the art is a copy and the objects stay.
fn symbol_art(d: &Document, ids: &[NodeId], keep_art: bool) -> Result<Node> {
    let to = ids.last().filter(|_| !keep_art).and_then(|id| d.parent_of(*id));
    let taken = ids.iter().filter_map(|id| crate::cmd::textwrap::taken_to(d, *id, to));
    as_one_art(taken.map(std::borrow::Cow::into_owned).collect()).ok_or_else(|| EngineError::Other("nothing selected".into()))
}

pub(super) fn symbol_new(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.new";
    let ids = art_roots(s, p, C)?;
    // `keepArt` leaves the art as ordinary art instead of replacing it with an instance.
    let keep_art = switch_or(p, "keepArt", false, C)?;
    if !keep_art {
        refuse_clipping_path(&s.doc()?.doc, &ids, C, "a symbol instance")?;
    }
    let mut art = symbol_art(&s.doc()?.doc, &ids, keep_art)?;
    crate::cmd::threads::keep_shown_text(&s.doc()?.doc, &mut art);
    let (art, size, c) = normalize(art)?;
    let name = s.doc()?.doc.unique_symbol_name(str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()).unwrap_or("New Symbol"));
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
    let (name, art) = match &existing {
        Some((_, name)) => (name.clone(), None),
        None => {
            refuse_clipping_path(&st.doc, &ids, C, "a linked symbol")?;
            let mut art = symbol_art(&st.doc, &ids, false)?;
            crate::cmd::threads::keep_shown_text(&st.doc, &mut art);
            (st.doc.unique_symbol_name("Linked Artwork"), Some(normalize(art)?))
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
    let new_name = str_param(p, "newName").map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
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
            fit_overrides(d, &instances_of(d, Some(&final_name)));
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
    match str_param(p, "name") {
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

/// The plain art of instance `inst` in document space (fresh ids), with the instance's own
/// appearance changes, stain and generated color, placed through its symbol's 9-slice
/// guides when it has them. The art's bounding boxes turn with the instance's own box, so after
/// Reset Bounding Box they stand as the instance's box does. The instance's opacity mask goes on
/// the art or on a wrapper when the art already has a mask. The wrapper carries the instance's
/// compositing, object effects ([`vectorcraft_doc::symbol_overrides::art_effects`]) and box angle, and
/// the text wrap options that the art has in the symbol.
fn expanded_instance(d: &mut Document, inst: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return None };
    let sym = d.symbols.iter().find(|s| &s.name == symbol)?;
    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, inst);
    let art = d.place_symbol_art_for_angle(symbol, &art, *xf, inst.bbox_angle)?;
    let mut art = d.reid_with_connectors(&art);
    art.keep_connector_routes();
    let mask = &inst.extras().mask;
    let effects = vectorcraft_doc::symbol_overrides::art_effects(inst);
    if inst.isolate
        || inst.knockout_shape
        || inst.opacity < 1.0
        || inst.blend != vectorcraft_color::BlendMode::Normal
        || !effects.is_empty()
        || (mask.is_some() && art.extras().mask.is_some())
    {
        let wrap = art.extras_mut().wrap.take();
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        group.extras_mut().wrap = wrap;
        group.bbox_angle = inst.bbox_angle;
        group.appearance.effects = effects;
        group.opacity = inst.opacity;
        group.blend = inst.blend;
        group.isolate = inst.isolate;
        group.knockout = vectorcraft_doc::Knockout::Off;
        group.knockout_shape = inst.knockout_shape;
        group.extras_mut().mask = mask.clone();
        return Some(group);
    }
    if let Some(mask) = mask {
        art.extras_mut().mask = Some(mask.clone());
    }
    Some(art)
}

/// Give `art`, which [`expanded_instance`] made of `inst`, the text wrap options of `inst`
/// ([`Node::take_text_wrap`]). When the art is a group whose objects share text wrap options, these
/// objects take the instance's instead, unless they are too large together
/// ([`Node::replace_shared_text_wrap`]). Art too large for the instance's options keeps those the
/// symbol's art has, and the loss is noted ([`note_dropped`]) unless those are the same.
fn take_instance_wrap(art: &mut Node, inst: &Node) {
    if art.replace_shared_text_wrap(inst) {
        return;
    }
    let own = art.extras().wrap;
    let found = art.found_text_wrap();
    // Objects that share options keep them only when they are too large for the instance's.
    let members_too_large = own.is_none() && found.is_some();
    let dropped = art.take_text_wrap(inst) || members_too_large;
    if own.is_some() && art.extras().wrap.is_none() {
        art.extras_mut().wrap = own;
    }
    note_dropped(dropped && inst.extras().wrap.is_some() && found != inst.extras().wrap);
}

/// The placement estimate for instance `inst` in `d`: its
/// symbol's object count with the art of its opacity masks, or
/// [`vectorcraft_doc::NineSliceMap::most_placed`] when it is placed through 9-slice guides, plus
/// a possible wrapper for instance compositing, effects or a mask, plus the
/// art of the instance's opacity mask. 0 for any other object.
fn expanded_bound(d: &Document, inst: &Node) -> u64 {
    let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return 0 };
    let Some(sym) = d.symbols.iter().find(|s| &s.name == symbol) else { return 0 };
    let extras = inst.extras();
    let dynamic = !extras.symbol_overrides.is_empty();
    let most = match d.symbol_slice_map(symbol, *xf) {
        Some(m) if dynamic || extras.repeater_color.is_some() => m.most_placed(&vectorcraft_doc::symbol_overrides::instance_art(&sym.art, inst), d),
        Some(m) => m.most_placed(&sym.art, d),
        None if dynamic => vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst).count_with_masks() as u64,
        None => sym.art.count_with_masks() as u64,
    };
    let mask = inst.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks() as u64);
    most.saturating_add(1).saturating_add(mask)
}

/// Estimating a colored placement can copy its source. Stop estimating as soon as the request
/// cannot fit, before paying to resolve the paints of the remaining instances.
fn expansion_fits(costs: impl Iterator<Item = u64>) -> bool {
    take_costs(&mut (MAX_EXPAND_NODES as u64), costs).is_ok()
}

/// Takes `costs` out of `left`, the objects a command may still make; an error as soon as they don't
/// fit, which leaves `left` as it was.
fn take_costs(left: &mut u64, mut costs: impl Iterator<Item = u64>) -> Result<()> {
    *left = costs.try_fold(*left, u64::checked_sub).ok_or_else(|| EngineError::Other("Too many pieces to make at once".into()))?;
    Ok(())
}

/// Replace instances `ids` with their art ([`expanded_instance`]). A hidden or
/// locked instance's art stays hidden or locked, and the art keeps the instance's text wrap. Returns
/// each replaced instance's id with its art's id. Fails before any edit when the instances together
/// would make more than [`MAX_EXPAND_NODES`] objects, and when the art of one in an Intertwine
/// group can't be intertwined, naming command `cmd`.
fn break_links(d: &mut Document, ids: &[NodeId], cmd: &str) -> Result<Vec<(NodeId, NodeId)>> {
    break_links_within(d, ids, &mut (MAX_EXPAND_NODES as u64), cmd)
}

/// [`break_links`] for a command that may still make `left` objects, which the art made here is
/// taken out of.
fn break_links_within(d: &mut Document, ids: &[NodeId], left: &mut u64, cmd: &str) -> Result<Vec<(NodeId, NodeId)>> {
    take_costs(left, ids.iter().filter_map(|id| d.node(*id)).map(|n| expanded_bound(d, n)))?;
    let mut out = vec![];
    for id in ids {
        let Some(inst) = d.node(*id).cloned() else { continue };
        let Some(mut art) = expanded_instance(d, &inst) else { continue };
        let (par, idx, _) = d.position(*id).ok_or(EngineError::NoNode(*id))?;
        take_instance_wrap(&mut art, &inst);
        art.visible &= inst.visible;
        art.locked |= inst.locked;
        let aid = art.id;
        d.remove(*id)?;
        d.insert(par, idx, art)?;
        out.push((*id, aid));
    }
    let made: Vec<NodeId> = out.iter().map(|(_, art)| *art).collect();
    crate::cmd::intertwine::check_placed(d, &made, cmd)?;
    Ok(out)
}

/// A sampled symbol stays linked when expansion would lose its projection or row effects.
pub(crate) fn sampled_instance_stays_linked(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.extras().repeater_color.is_some() && needs_live_instance(n)
}

/// Is `n` in perspective, or does a fill or stroke of it have effects? Its art alone loses those.
fn needs_live_instance(n: &Node) -> bool {
    n.projection().is_some() || n.appearance.items.iter().any(|item| item.visible() && item.effects().iter().any(|e| e.visible))
}

/// Does expanding a Repeat make art of the copies of symbol instance `n`? Those whose paints are
/// sampled become art; `recolored` says that the Repeat samples them.
pub(crate) fn sampling_makes_art(n: &Node, recolored: bool) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && (recolored || n.extras().repeater_color.is_some()) && !needs_live_instance(n)
}

/// Bake sampled symbol paints into editable art at this node. Leave its children to
/// Repeat expansion, which must lay out their live Repeats before baking their sources.
pub(crate) fn expand_colored_instance(d: &mut Document, art: &mut Node, left: &mut u64, mut depth: usize) -> Result<usize> {
    while matches!(art.kind, NodeKind::SymbolInstance { .. }) && art.extras().repeater_color.is_some() && !sampled_instance_stays_linked(art) {
        if depth >= vectorcraft_doc::depth::MAX_DEPTH {
            return Err(EngineError::Other(crate::TOO_DEEP.into()));
        }
        let refusal = || EngineError::Other("Too many or unresolved sampled symbol pieces to expand".into());
        *left = left.checked_sub(expanded_bound(d, art)).ok_or_else(refusal)?;
        let mut placed = expanded_instance(d, art).ok_or_else(refusal)?;
        take_instance_wrap(&mut placed, art);
        placed.visible &= art.visible;
        placed.locked |= art.locked;
        *art = placed;
        depth += 1;
    }
    Ok(depth)
}

/// Object › Expand: the symbol instances under `roots` of `d` ([`expandable_instances`]) replaced
/// by their art, as Break Link places it, each keeping the instance's id and place. The instances
/// that art holds stay instances. A hidden or locked instance's art stays hidden or locked. When
/// the instances together would make more than [`MAX_EXPAND_NODES`] objects, all of them stay
/// instances, and so do those in `kept`. Returns whether any instance was expanded.
pub(crate) fn expand_instances_under(d: &mut Document, roots: &[NodeId], kept: &std::collections::HashSet<NodeId>) -> Result<bool> {
    let mut ids = expandable_instances(d, roots);
    ids.retain(|id| !kept.contains(id));
    if !expansion_fits(ids.iter().filter_map(|id| d.node(*id)).map(|n| expanded_bound(d, n))) {
        return Ok(false);
    }
    let mut any = false;
    for id in ids {
        any |= expand_in_place(d, id)?;
    }
    Ok(any)
}

/// Symbol instance `id` of `d` replaced by its art ([`expanded_instance`]), which keeps the
/// instance's id, place and text wrap and stays hidden or locked as it was. → whether it was
/// replaced.
fn expand_in_place(d: &mut Document, id: NodeId) -> Result<bool> {
    let Some(inst) = d.node(id).cloned() else { return Ok(false) };
    let Some(mut art) = expanded_instance(d, &inst) else { return Ok(false) };
    let (par, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
    art.id = id;
    take_instance_wrap(&mut art, &inst);
    art.visible &= inst.visible;
    art.locked |= inst.locked;
    d.remove(id)?;
    d.insert(par, idx, art)?;
    Ok(true)
}

/// Whether symbol instance `inst` is on a perspective plane or has effects on its fills and
/// strokes, so that [`expand_drawn_instance`] gives the art drawn for it.
pub(crate) fn expands_as_drawn(inst: &Node) -> bool {
    inst.projection().is_some() || inst.appearance.items.iter().any(|item| item.visible() && item.effects().iter().any(|e| e.visible))
}

/// Symbol instance `id` of `d` replaced by the art it draws, which keeps the instance's id, place,
/// visibility and lock: editable art ([`expanded_instance`]), or, for an instance on a perspective
/// plane or with effects on its fills and strokes, the art drawn for it
/// ([`crate::cmd::flatten::instance_group_as_drawn`]). The estimate of what it makes
/// ([`expanded_bound`]) comes off `left`, and so do the objects drawn art has past it: the copies of
/// a Repeat and the outlines of type. The copies of raised members in drawn art keep their marks inside
/// a compound shape or a Pathfinder effect ([`crate::cmd::intertwine::marks_around`]). → whether it was
/// replaced; `None` when it does not fit.
pub(crate) fn expand_drawn_instance(d: &mut Document, id: NodeId, left: &mut u64) -> Result<Option<bool>> {
    let Some(inst) = d.node(id).cloned() else { return Ok(Some(false)) };
    let bound = expanded_bound(d, &inst);
    let Some(rest) = left.checked_sub(bound) else { return Ok(None) };
    *left = rest;
    if !expands_as_drawn(&inst) {
        return expand_in_place(d, id).map(Some);
    }
    let faces = crate::cmd::flatten::shows_faces(d, &inst);
    let _marks = crate::cmd::intertwine::marks_around(d, id);
    let Some((mut art, wrap_dropped)) = crate::cmd::flatten::instance_group_as_drawn(d, &inst, faces) else { return Ok(Some(false)) };
    vectorcraft_render::effects::settle_object_pieces(d, &mut art, crate::cmd::flatten::in_clipping_path(d, id));
    let Some(rest) = left.checked_sub((art.count_with_masks() as u64).saturating_sub(bound)) else { return Ok(None) };
    *left = rest;
    let art = Node { id, visible: inst.visible, locked: inst.locked, ..d.reid(&art) };
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = art;
    note_dropped(wrap_dropped);
    Ok(Some(true))
}

/// The symbol instances under `roots` of `d` that Object › Expand turns into their art: those
/// without effects (Expand Appearance bakes the others), with no effects on their fills and
/// strokes, not in perspective, and whose symbol `d` holds. The instances in blends, repeats and
/// Intertwine groups are left to Expand, which turns those into plain groups. The instances that
/// add nothing to a clipping region ([`InstanceClip`]) are left out: their art would add to it.
pub(crate) fn expandable_instances(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    fn collect(d: &Document, n: &Node, clip: InstanceClip, out: &mut Vec<NodeId>) {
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
            _ => {
                for (i, c) in n.children().into_iter().flatten().enumerate() {
                    collect(d, c, clip.child(n, i), out);
                }
            }
        }
    }
    let mut out = vec![];
    for n in roots.iter().filter_map(|r| d.node(*r)) {
        collect(d, n, InstanceClip::of(d, n.id), &mut out);
    }
    out
}

/// An instance that is a clipping path or in one adds nothing to the clipping region
/// ([`Node::clip_shapes`]). The art that a clip group in a clipping path clips is not in the
/// clipping path, except in an envelope, which bends everything in a clipping path as part of the
/// region ([`vectorcraft_doc::live::Hooks::clipping`]).
#[derive(Clone, Copy, Default)]
pub(crate) struct InstanceClip {
    pub(crate) adds_nothing: bool,
    in_envelope: bool,
}

impl InstanceClip {
    /// The place of object `id` of `d`.
    pub(crate) fn of(d: &Document, id: NodeId) -> Self {
        let mut clip = Self::default();
        let Some(path) = d.index_path(id) else { return clip };
        let Some((&layer, rest)) = path.split_first() else { return clip };
        let Some(mut n) = d.layers.get(layer) else { return clip };
        for &index in rest {
            clip = clip.child(n, index);
            let Some(child) = n.children().and_then(|children| children.get(index)) else { return Self::default() };
            n = child;
        }
        clip
    }

    /// The place of child `index` of `n`, which is at this place.
    pub(crate) fn child(self, n: &Node, index: usize) -> Self {
        if matches!(n.kind, NodeKind::Envelope { .. }) {
            Self { in_envelope: true, ..self }
        } else if n.clips() {
            Self { adds_nothing: index == 0 || (self.in_envelope && self.adds_nothing), ..self }
        } else {
            self
        }
    }
}

/// How many objects [`break_links`] and [`expand_instances_under`] may make at once.
pub(crate) const MAX_EXPAND_NODES: usize = 1_000_000;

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
    let ids = selected_instances(s, p)?;
    if ids.is_empty() {
        return Err(EngineError::Other("no symbol instances selected".into()));
    }
    let iso = s.doc()?.isolation;
    let break_all = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<Vec<NodeId>> {
        let fresh = d.new_art.get();
        let made = d.keep_template_sources(&ids, |d| break_links(d, &ids, "symbol.breakLink"))?;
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
    let (out, wrap_dropped) = with_dropped(|| s.edit("Break Link to Symbol", break_all))?;
    let mut reply = json!({ "ids": ids_json(&out) });
    warn_dropped(&mut reply, wrap_dropped);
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
        crate::cmd::settle_interaction(s)?;
        s.end_text_edit();
    }
    let ids = art_roots(s, p, C)?;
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
    let mut art = symbol_art(&s.doc()?.doc, &ids, keep_art)?;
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
        let art = d.reid_with_connectors(&art);
        if let Some(sym) = d.symbols.iter_mut().find(|x| x.name == name) {
            sym.art = Arc::new(art);
        }
        set_natural_size(d, &name, Some(size));
        let fix = Affine::scale_non_uniform(size.0 / old.0, size.1 / old.1);
        let instances = family_instances(d, &name);
        for i in &instances {
            if let Some(NodeKind::SymbolInstance { xf, .. }) = d.node_mut(*i).map(|n| &mut n.kind) {
                *xf *= fix;
            }
        }
        let mut wrap = WrapRefreshBudget::new();
        // A nested symbol replaced for one instance stays replaced while the new art has it.
        super::variants::derive_variants(d, &mut wrap)?;
        // Each instance keeps its appearance changes to the objects the new art still has.
        fit_overrides(d, &instances);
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
    if let Some(se) = &session {
        crate::cmd::symboledit::leave_editing(s, se)?;
    }
    Ok(json!({ "name": name, "id": id.map(|i| i.0) }))
}

/// Is `n` an instance of one of the symbols `names`?
fn instance_of(n: &Node, names: &[String]) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol))
}

/// Does `n`, or a node under it (opacity masks included), place one of the symbols `names`?
fn places_any(n: &Node, names: &[String]) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| found |= instance_of(m, names));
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
/// nesting: instances that the placed art holds stay. Fails before any edit when the instances
/// together would make more objects than the command has `left` ([`break_links_within`]), and when
/// the art of one in an Intertwine group can't be intertwined, naming command `cmd`.
fn take_from_stored_art(d: &mut Document, names: &[String], expand: bool, left: &mut u64, cmd: &str) -> Result<()> {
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
    let mut take = Take { names, expand, in_dynamic: false, placed: vec![] };
    let mut masked = vec![];
    d.walk(|n| {
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| places_any(&m.art, names)) {
            masked.push((n.id, Arc::clone(&mask.art)));
        }
    });
    for (id, art) in masked {
        let art = Arc::new(art_without_instances(d, &art, &mut take));
        if let Some(n) = d.node_mut(id)
            && let Some(mask) = n.extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
    }
    let mut changed = vec![];
    for i in 0..d.symbols.len() {
        if !names.contains(&d.symbols[i].name) && !is_edited(d, &d.symbols[i].name) && places_any(&d.symbols[i].art, names) {
            let art = Arc::clone(&d.symbols[i].art);
            take.in_dynamic = d.symbols[i].dynamic;
            d.symbols[i].art = Arc::new(art_without_instances(d, &art, &mut take));
            changed.push((d.symbols[i].name.clone(), art));
        }
    }
    // The appearance changes and replacements of the instances follow the objects of the changed art;
    // those of a variant's instances follow with its base's.
    changed.retain(|(name, _)| d.variant_base(name).is_none());
    for (name, old) in &changed {
        crate::cmd::symboledit::follow_art_change(d, name, old);
    }
    take.in_dynamic = false;
    for i in 0..d.graph_designs.len() {
        if places_any(&d.graph_designs[i].art, names) {
            let art = Arc::clone(&d.graph_designs[i].art);
            d.graph_designs[i].art = Arc::new(art_without_instances(d, &art, &mut take));
        }
    }
    for i in 0..d.patterns.len() {
        let art = std::mem::take(&mut d.patterns[i].art);
        d.patterns[i].art = list_without_instances(d, art, &mut take);
    }
    if let Some(art) = d.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()).map(|p| std::mem::take(&mut p.art)) {
        let art = list_without_instances(d, art, &mut take);
        if let Some(p) = d.pattern_edit.as_mut().and_then(|pe| pe.original.as_mut()) {
            p.art = art;
        }
    }
    // A changed brush is merged into its entry, which keeps the fields the brush definition does
    // not read, as [`rename_in_brushes`] does.
    let mut stored = d.unknown.get(brush::DOC_KEY).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut changed = false;
    for raw in &mut stored {
        let Ok(mut b) = brush::Brush::from_json(raw.clone()) else { continue };
        if !b.art().into_iter().any(|n| places_any(n, names)) {
            continue;
        }
        let base = json!(b);
        for art in b.art_mut() {
            let before = take.placed.len();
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
    crate::cmd::intertwine::check_placed(d, &take.placed, cmd)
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

/// What [`take_from_stored_art`] takes out of the art it goes through, and what it put there.
struct Take<'a> {
    names: &'a [String],
    /// Expand the instances; else they go.
    expand: bool,
    /// The art is a dynamic symbol's, whose instances may change the opacity and blending mode of
    /// the instance that expands.
    in_dynamic: bool,
    /// The ids of the art put in place of instances.
    placed: Vec<NodeId>,
}

/// `art` with its instances of `names` expanded or taken out ([`without_instances`]); an empty
/// group when the whole art was an instance that goes.
fn art_without_instances(d: &mut Document, art: &Node, take: &mut Take) -> Node {
    without_instances(d, art.clone(), take).unwrap_or_else(|| Node::group(d.alloc_id(), vec![]))
}

/// The objects `list` with their instances of `names` expanded or taken out ([`without_instances`]).
fn list_without_instances(d: &mut Document, list: Vec<Arc<Node>>, take: &mut Take) -> Vec<Arc<Node>> {
    list.into_iter()
        .filter_map(|c| if places_any(&c, take.names) { without_instances(d, Arc::unwrap_or_clone(c), take).map(Arc::new) } else { Some(c) })
        .collect()
}

/// `n` with its instances of `names` expanded or taken out ([`take_from_stored_art`]); `None` when
/// `n` itself goes. An instance whose art can't be placed stays. The art takes the instance's id, so
/// what names the instance, such as an appearance change to it, follows to the art.
fn without_instances(d: &mut Document, mut n: Node, take: &mut Take) -> Option<Node> {
    if let Some(art) = n.extras().mask.as_deref().filter(|m| places_any(&m.art, take.names)).map(|m| Arc::clone(&m.art)) {
        let art = Arc::new(art_without_instances(d, &art, take));
        if let Some(mask) = n.extras_mut().mask.as_mut() {
            mask.art = art;
        }
    }
    if instance_of(&n, take.names) {
        if !take.expand {
            return None;
        }
        let Some(mut art) = expanded_instance(d, &n) else { return Some(n) };
        // A changed opacity or blending mode of the instance adds to the art's own, so that art keeps
        // its own inside a group. (Compositing of the instance itself has made that group already.)
        let normal = vectorcraft_color::BlendMode::Normal;
        if take.in_dynamic && n.opacity >= 1.0 && n.blend == normal && (art.opacity < 1.0 || art.blend != normal) {
            let wrap = art.extras_mut().wrap.take();
            art = Node::group(n.id, vec![Arc::new(art)]);
            art.extras_mut().wrap = wrap;
            art.bbox_angle = n.bbox_angle;
        }
        take_instance_wrap(&mut art, &n);
        art.visible &= n.visible;
        art.locked |= n.locked;
        art.id = n.id;
        take.placed.push(art.id);
        return Some(art);
    }
    if let Some(children) = n.children_mut() {
        let old = std::mem::take(children);
        *children = list_without_instances(d, old, take);
    }
    Some(n)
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
/// all of them together may make `left` objects. An error leaves `d` part way.
fn take_instances(d: &mut Document, names: &[String], expand: bool, mut left: u64, cmd: &str) -> Result<()> {
    for _ in 0..=MAX_DELETE_ROUNDS {
        let inst = layer_instances(d, names);
        let nested = placed_in_stored_art(d, names);
        if inst.is_empty() && !nested {
            return Ok(());
        }
        keep_replacements(d, names);
        if expand {
            break_links_within(d, &inst, &mut left, cmd)?;
        } else {
            remove_each(d, &inst)?;
        }
        if nested {
            take_from_stored_art(d, names, expand, &mut left, cmd)?;
        }
    }
    if !layer_instances(d, names).is_empty() || placed_in_stored_art(d, names) {
        return Err(EngineError::Other("the symbols are nested too deeply to expand their instances".into()));
    }
    Ok(())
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
    if let Some(name) = names.iter().find(|n| !d.symbols.iter().any(|x| &x.name == *n)) {
        return Err(bad(C, format!("no symbol named `{name}`")));
    }
    // A symbol goes with its variants, and a variant's name stands for its base symbol.
    let several = names.len() > 1;
    let mut family: Vec<String> = Vec::with_capacity(names.len());
    for name in names.iter().flat_map(|n| d.symbol_family(d.base_symbol(n))) {
        if !family.contains(&name) {
            family.push(name);
        }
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
    let delete = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<()> {
        if editing {
            crate::cmd::symboledit::finish(d, sel);
        }
        let clear = |d: &mut Document| take_instances(d, &names, expand, MAX_EXPAND_NODES as u64, C);
        // Expanding an instance may not take a Template Repeater's last source, and deleting it may.
        if expand {
            let all = layer_instances(d, &names);
            d.keep_template_sources(&all, clear)?;
        } else {
            clear(d)?;
        }
        remove_symbols(d, &names.iter().cloned().collect());
        Ok(())
    };
    let ((), wrap_dropped) = with_dropped(|| crate::cmd::symboledit::edit_out(s, editing, label, delete))?;
    if let Some(se) = &session {
        crate::cmd::symboledit::leave_editing(s, se)?;
    }
    if !wrap_dropped {
        return ok();
    }
    let mut reply = json!({});
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

pub(super) fn symbol_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.duplicate";
    let d = &s.doc()?.doc;
    let name = d.base_symbol(name_param(p, C)?).to_string();
    let sym = d.symbols.iter().find(|x| x.name == name).cloned().ok_or_else(|| bad(C, format!("no symbol named `{name}`")))?;
    let given = str_param(p, "newName").map(str::trim).filter(|n| !n.is_empty());
    let new = d.unique_symbol_name(&given.map_or_else(|| format!("{} copy", name.trim()), str::to_string));
    let size = natural_size(d, &name);
    let reg = d.symbol_registration(&name);
    let export = d.symbol_export_type(&name);
    let nine = d.symbol_nine_slice(&name);
    let pixel = d.symbol_pixel_aligned(&name);
    s.edit("Duplicate Symbol", |d, _| {
        let art = d.reid_with_connectors(&sym.art);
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
            for id in &ids {
                let (old, other) = match d.node(*id).map(|n| &n.kind) {
                    // An instance of a variant already shows its base symbol, with its own changes.
                    Some(NodeKind::SymbolInstance { symbol, .. }) if d.variant_base(symbol) == Some(name.as_str()) => continue,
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

/// The name that makes a group a symbol set ([`is_symbol_set`]).
pub(crate) const SYMBOL_SET: &str = "Symbol Set";

/// The Symbol Set Density the Symbol Sprayer gives a new set when none is given.
pub(crate) const DEFAULT_SPRAY_DENSITY: f64 = 5.0;

/// Whether `n` is a symbol set: the group the Symbol Sprayer sprays instances into.
pub fn is_symbol_set(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. }) && n.name.as_deref() == Some(SYMBOL_SET)
}

pub(super) fn symbol_spray(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.spray";
    let pts = points(p, C)?;
    let st = s.doc()?;
    let name = resolve_symbol(&st.doc, p, C)?;
    let radius = number_or(p, "radius", 40.0, C)?.clamp(1.0, 2000.0);
    let density = number_or(p, "density", DEFAULT_SPRAY_DENSITY, C)?.clamp(1.0, 10.0);
    let scale = number_or(p, "scale", 1.0, C)?.clamp(0.01, 100.0);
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
        let doomed: Vec<NodeId> = scope
            .into_iter()
            .filter(|id| {
                d.node(*id).is_some_and(|n| {
                    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if d.base_symbol(symbol) == name)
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
    let radius = number_or(p, "radius", 40.0, C)?.clamp(1.0, 2000.0);
    let intensity = number_or(p, "intensity", 5.0, C)?.clamp(1.0, 10.0) / 10.0;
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
        let mut v =
            if st.selection.is_empty() { instances_of(d, None) } else { instances_in(st.selection.objects.iter().filter_map(|id| d.node(*id))) };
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
                        n.transform(about(Affine::rotate(if alt && avg.is_none() { -a } else { a })), false);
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
/// so do the clipping path of a clip group and the ruler guides above a layer's art. Returns how
/// many moved.
fn restack(d: &mut Document, ids: &std::collections::HashSet<NodeId>, back: bool) -> Result<usize> {
    let parents: std::collections::BTreeSet<Option<NodeId>> = ids.iter().map(|id| d.parent_of(*id)).collect();
    let mut moved = 0;
    for par in parents {
        let floor = usize::from(par.and_then(|p| d.node(p)).is_some_and(Node::clips));
        let ch = d.children_mut(par)?;
        let len = Node::guide_run_start(ch);
        if len <= floor + 1 {
            continue;
        }
        let picked = |n: &Arc<Node>| ids.contains(&n.id);
        if back {
            for i in floor + 1..len {
                if picked(&ch[i]) && !picked(&ch[i - 1]) {
                    ch.swap(i - 1, i);
                    moved += 1;
                }
            }
        } else {
            for i in (floor..len - 1).rev() {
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

        assert_eq!(expand_drawn_instance(&mut doc, id, &mut 1_000).unwrap(), Some(true));
        let mut combining = 0;
        doc.node(id).unwrap().walk(&mut |n| {
            assert!(!n.extras().object_pieces, "{n:?}");
            combining += usize::from(n.appearance.effects.iter().any(|e| e.id == "pathfinder.add"));
        });
        assert_eq!(combining, 1);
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
        take_instances(&mut Document::clone(d), &names, true, both, "symbol.delete").unwrap();
        let err = take_instances(&mut Document::clone(d), &names, true, both - 1, "symbol.delete").unwrap_err();
        assert!(err.to_string().contains("Too many pieces"), "{err}");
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

            assert_eq!(expand_drawn_instance(&mut d, id, &mut 1_000).unwrap(), Some(true));

            let mut found = 0;
            d.node(id).unwrap().walk(&mut |n| found += usize::from(n.extras().raised_copy));
            assert_eq!(found, marks, "in a compound shape: {compound}");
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
