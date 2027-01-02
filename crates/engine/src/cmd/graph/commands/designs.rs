//! Object › Graph › Design…, and the graphs that follow their designs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::convert::Infallible;
use std::sync::Arc;

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_doc::{ClippingPathAt, Document, GraphDesign, GraphSpec, Node, PatternDef, art_symbol_references};
use vectorcraft_graph::{
    design_names, draws_with, holds, names_design, names_in, redraw_in, refit_designs, reframed, regenerate, rename_in, rename_series, unused_designs,
};

use crate::cmd::clipboard::resources::{Imported, import_graph_designs};
use crate::cmd::inline::symbols_sized;
use crate::cmd::repeater::{WrappedMasks, refresh_stored_inline_wrap};
use crate::cmd::swatchlib::{concealed_library_id, shown_library_id};
use crate::cmd::textwrap::WrapRefreshBudget;
use crate::cmd::tile_fit::original_tile;
use crate::cmd::typecmd::{refresh_bounds, refresh_bounds_for_first_frame, refresh_bounds_in};
use crate::cmd::{bad, str_param};
use crate::{NodeId, Result, Session};

/// The library param `library` names: a document Other Library… loaded (`swatch.library.load`)
/// that holds graph designs, by its id, the id a reply showed for it, or its name (in any case, as
/// swatch library names are matched). `None` without
/// `library`.
fn library_param(s: &Session, p: &Value, cmd: &str) -> Result<Option<Arc<Document>>> {
    let key = match p.get("library") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(k)) => k.as_str(),
        Some(_) => {
            let list = "graph.design";
            return Err(bad(cmd, format!("`library` is a library id or name (see {list})")));
        }
    };
    let libs = &s.graph_design_libraries;
    let own = concealed_library_id(s, key);
    libs.get(key)
        .or_else(|| own.as_deref().and_then(|id| libs.get(id)))
        .or_else(|| libs.iter().find(|l| l.name.eq_ignore_ascii_case(key)))
        .map(|l| Some(l.doc.clone()))
        .ok_or_else(|| bad(cmd, format!("no library `{key}`")))
}

/// The loaded libraries' designs, as lists show them: `[{library, name, designs}]`; `None` when no
/// loaded library holds graph designs.
pub(super) fn libraries_json(s: &Session) -> Option<Value> {
    let libs: Vec<Value> = s
        .graph_design_libraries
        .iter()
        .map(|l| json!({ "library": shown_library_id(s, &l.id), "name": l.name, "designs": design_names(&l.doc) }))
        .collect();
    (!libs.is_empty()).then(|| json!(libs))
}

/// The library design `p`'s `design` names, with the library to bring it in from, when `p` gives a
/// `library` and the document has no design of that name: the document's own design of a name is
/// the one a graph draws with.
pub(super) fn from_library(s: &Session, p: &Value, cmd: &str) -> Result<Option<(Arc<Document>, String)>> {
    let Some(lib) = library_param(s, p, cmd)? else { return Ok(None) };
    let Some(Value::String(n)) = p.get("design") else { return Ok(None) };
    if s.doc()?.doc.graph_designs.iter().any(|x| x.name == *n) {
        return Ok(None);
    }
    if !lib.graph_designs.iter().any(|x| x.name == *n) {
        return Err(bad(cmd, format!("no design named `{n}`")));
    }
    Ok(Some((lib, n.clone())))
}

/// Add designs `names` of library `lib` to `d` with the resources their art uses, and redraw the
/// graphs that already name a design the document lacked: one of `names`, or one their art uses
/// ([`Imported::redraw_own_graphs`]). The graphs in the art of the symbols that came in are drawn with
/// the designs the document kept. → the warnings of both.
pub(super) fn bring_in(d: &mut Document, lib: &Document, names: &[String]) -> Result<Vec<String>> {
    let mut imported = import_graph_designs(lib, d, names)?;
    imported.redraw_own_graphs(d, &[])?;
    Ok(imported.warnings)
}

/// [`bring_in`] library design `name` for graph `id`, whose new spec is `spec`: when that redraws
/// the graph, `spec` takes the rectangle the redraw gave it, so a graph moved or resized since it
/// was last drawn stays where it is.
pub(super) fn bring_in_for(d: &mut Document, lib: &Document, name: &str, id: NodeId, spec: &mut GraphSpec) -> Result<Vec<String>> {
    let warnings = bring_in(d, lib, &[name.to_string()])?;
    if let Some(g) = d.node(id).and_then(|n| n.extras().graph.as_deref()) {
        spec.rect = g.rect;
    }
    Ok(warnings)
}

/// Regenerate the graphs whose series use one of the designs `names` (they were added or removed), in the
/// layers, in opacity-mask art, in symbols' art, in pattern tiles and in brush art. → the warnings about
/// area type in stored art that does not wrap around the graphs as they are now.
fn refresh_graphs_using(d: &mut Document, names: &BTreeSet<String>) -> Result<Vec<String>> {
    let none = BTreeSet::new();
    refresh_graphs(d, names, &[], [&none; 3])
}

/// Regenerate the graphs that draw a series with one of the designs `names`, in the layers, in
/// opacity-mask art, in symbols' art, in pattern tiles and in brush art, except those in the subtrees of
/// `skip` and in the art of the symbols, the patterns and the brushes that `skip_stored` names, in that
/// order. Area type in the masks, symbols, tiles and brush art wraps around the graphs drawn again there.
/// The end of the edit wraps the type in the layers. → the warnings about type in stored art that keeps
/// its wrap shapes.
pub(crate) fn refresh_graphs(
    d: &mut Document,
    names: &BTreeSet<String>,
    skip: &[NodeId],
    skip_stored: [&BTreeSet<String>; 3],
) -> Result<Vec<String>> {
    if names.is_empty() {
        return Ok(vec![]);
    }
    let [skip_symbols, skip_patterns, skip_brushes] = skip_stored;
    let mut wrap = WrapRefreshBudget::new();
    let before = d.clone();
    let mut skipped = HashSet::new();
    for n in skip.iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |m| {
            skipped.insert(m.id);
        });
    }
    let (mut ids, mut masked) = (vec![], vec![]);
    d.walk(|n| {
        if skipped.contains(&n.id) {
            return;
        }
        if n.extras().graph.as_deref().is_some_and(|g| names.iter().any(|name| draws_with(g, name))) {
            ids.push(n.id);
        }
        if n.extras().mask.as_deref().is_some_and(|m| holds(&m.art, names)) {
            masked.push(n.id);
        }
    });
    for id in ids {
        if let Some(spec) = d.node(id).and_then(|n| n.extras().graph.as_deref().cloned()) {
            regenerate(d, id, spec)?;
        }
    }
    // The graphs in objects' opacity-mask art.
    for id in masked {
        let Some(mut art) = d.node(id).and_then(|n| n.extras().mask.as_deref()).map(|m| (*m.art).clone()) else { continue };
        redraw_in(d, &mut art, names);
        if let Some(mask) = d.node_mut(id).and_then(|n| n.extras_if_any()).and_then(|e| e.mask.as_deref_mut()) {
            mask.art = Arc::new(art);
        }
    }
    // And the graphs in symbols' art, which instances draw.
    let symbols: BTreeSet<String> = d.symbols.iter().map(|s| s.name.clone()).filter(|s| !skip_symbols.contains(s)).collect();
    let shown: BTreeSet<String> = redraw_symbols_with_designs(d, &symbols, names).into_iter().map(|(name, _)| name).collect();
    // And those in pattern tiles, and in the tile that canceling pattern editing brings back.
    let mut redrawn = redraw_patterns_with_designs(d, names, |p| !skip_patterns.contains(&p.name));
    let mut original_redrawn = false;
    if let Some(mut def) = original_tile(d).cloned()
        && redraw_tile(d, &mut def, names)
    {
        put_original_tile(d, def);
        original_redrawn = true;
    }
    if refresh_stored_inline_wrap(&before, d, &mut wrap).is_err() {
        wrap.keep_shapes();
    }
    // The graphs in brush art are drawn once the symbols that their designs show have their art.
    redraw_brushes_with_designs(d, names, |brush| !skip_brushes.contains(brush), &mut wrap);
    // The tiles that show the symbols drawn again. A pasted tile stays as it was copied.
    let (tiles, original_shows) = tiles_that_show(d, &shown);
    redrawn.extend(tiles.into_iter().filter(|p| !skip_patterns.contains(p)));
    fit_tiles(d, &redrawn, original_redrawn || original_shows);
    Ok(wrap.stored_warnings().into_iter().flatten().map(str::to_string).collect())
}

/// Fit the columns and markers of the graphs of `d` to their designs again, those in brush art included, once the type
/// of `before` was measured again to give `d` and the type in the designs is wrapped ([`refit_designs`]). Area type in
/// stored art wraps around the graphs that changed, and inline graphics take the sizes of the symbols that did, which
/// can change another design. `wrap` wraps the type in the stored art of its second document that changed since its
/// first, except in brush art, and gives a warning when type keeps the shapes it had. The caller wraps the type in the
/// layers and fits the tiles ([`crate::cmd::tile_fit::follow_measuring`]). → whether `d` changed, and the first warning.
pub(crate) fn refit_measured_designs(
    before: &Document,
    d: &mut Document,
    wrap: fn(&Document, &mut Document) -> Option<&'static str>,
) -> (bool, Option<&'static str>) {
    let (mut changed, mut warning) = (false, None);
    if d.graph_designs.is_empty() {
        return (changed, warning);
    }
    let mut fitted: Option<Document> = None;
    let mut in_brush_art = WrapRefreshBudget::after_measurement();
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let before = fitted.as_ref().unwrap_or(before);
        let names = reframed(before, d);
        if names.is_empty() {
            break;
        }
        let measured = d.clone();
        let brushes = brushes_with_graphs(d);
        // Measuring lays out all the type in a piece of art, so only the pieces with a graph to fit are measured.
        let to_fit = |art: &Arc<Node>| if holds(art, &names) { measured_art(d, art) } else { Arc::clone(art) };
        let stored: Vec<_> = brushes.roots().map(|(_, _, art)| to_fit(art)).collect();
        let mut in_brushes = stored.clone();
        let Some(symbols) = refit_designs(before, d, names, &mut in_brushes) else { break };
        changed = true;
        let changes = stored.into_iter().zip(in_brushes).map(|(was, now)| (!Arc::ptr_eq(&was, &now)).then_some((was, now))).collect();
        put_in_brushes(d, brushes, changes, &mut in_brush_art);
        for (name, old) in symbols {
            crate::cmd::symboledit::follow_art_change(d, &name, &old);
        }
        fitted = Some(d.clone());
        d.resolve_inline_art_with(&mut refresh_bounds_for_first_frame);
        let kept = wrap(&measured, d);
        warning = warning.or(kept);
    }
    (changed, warning.or_else(|| in_brush_art.stored_warnings().into_iter().flatten().next()))
}

/// The names of the patterns whose tile art shows one of `symbols`, in an instance or inline in type, directly or
/// through the art of other symbols, and whether the tile that canceling pattern editing brings back does.
fn tiles_that_show(d: &Document, symbols: &BTreeSet<String>) -> (BTreeSet<String>, bool) {
    if symbols.is_empty() {
        return (BTreeSet::new(), false);
    }
    // Each symbol with those whose art shows it.
    let mut shown_in: HashMap<&str, Vec<&str>> = HashMap::new();
    for s in &d.symbols {
        for inner in art_symbol_references(&s.art, true) {
            shown_in.entry(inner).or_default().push(&s.name);
        }
    }
    let mut todo: Vec<&str> = symbols.iter().map(String::as_str).collect();
    let mut showing: HashSet<&str> = HashSet::new();
    while let Some(name) = todo.pop() {
        if showing.insert(name) {
            todo.extend(shown_in.get(name).into_iter().flatten().copied());
        }
    }
    let shows = |p: &PatternDef| p.art.iter().any(|n| art_symbol_references(n, true).iter().any(|name| showing.contains(name)));
    let patterns = d.patterns.iter().filter(|p| shows(p)).map(|p| p.name.clone()).collect();
    (patterns, original_tile(d).is_some_and(shows))
}

/// Make `def` the pattern that canceling its editing brings back.
fn put_original_tile(d: &mut Document, def: PatternDef) {
    if let Some(p) = d.pattern_edit.as_mut().and_then(|e| e.original.as_mut()) {
        *p = def;
    }
}

/// Draw the graphs in the tiles of the patterns that `which` picks again that draw a series with one of
/// the designs `names`. → the names of the patterns whose art that changed. Their tiles stay as they are
/// ([`fit_tiles`] fits them).
pub(crate) fn redraw_patterns_with_designs(d: &mut Document, names: &BTreeSet<String>, which: impl Fn(&PatternDef) -> bool) -> BTreeSet<String> {
    let mut redrawn = BTreeSet::new();
    for i in 0..d.patterns.len() {
        let Some(mut def) = d.patterns.get(i).filter(|p| which(p)).cloned() else { continue };
        if redraw_tile(d, &mut def, names)
            && let Some(p) = d.patterns.get_mut(i)
        {
            redrawn.insert(def.name.clone());
            *p = def;
        }
    }
    redrawn
}

/// Fit the tiles of those of the patterns `names` that have Size Tile to Art on to their art, and with `original` the
/// tile that canceling pattern editing brings back. The tile of the pattern being edited fits the art in the layers
/// when the editing ends.
fn fit_tiles(d: &mut Document, names: &BTreeSet<String>, original: bool) {
    if let Some(mut def) = original_tile(d).filter(|def| original && def.size_tile_to_art).cloned() {
        def.tile = fitted_tile(&symbols_sized(d), &def);
        put_original_tile(d, def);
    }
    let edited = d.pattern_edit.as_ref().map(|e| e.pattern.clone());
    let fits = |p: &PatternDef| p.size_tile_to_art && names.contains(&p.name) && edited.as_ref() != Some(&p.name);
    if !d.patterns.iter().any(fits) {
        return;
    }
    let sized = symbols_sized(d);
    for p in d.patterns.iter_mut().filter(|p| fits(p)) {
        p.tile = fitted_tile(&sized, p);
    }
}

/// Whether the tile of `def` has Size Tile to Art on and is the one that fits its art in `d`.
pub(crate) fn tile_fits_art(d: &Document, def: &PatternDef) -> bool {
    def.size_tile_to_art && fitted_tile(&symbols_sized(d), def) == def.tile
}

/// The tile that fits the art of `def`, measured in `sized` ([`symbols_sized`]): the end of the edit lays out
/// the type that shows symbols inline.
fn fitted_tile(sized: &Document, def: &PatternDef) -> Rect {
    let mut def = def.clone();
    sized.resolve_trees_inline_art_with(&mut def.art, &mut refresh_bounds);
    def.fit_tile_to_art(sized);
    def.tile
}

/// Draw the graphs in the tile art of `def` again that draw a series with one of the designs `names`. →
/// whether that changed the art.
fn redraw_tile(d: &mut Document, def: &mut PatternDef, names: &BTreeSet<String>) -> bool {
    let mut changed = false;
    for n in def.art.iter_mut().filter(|n| holds(n, names)) {
        let old = Arc::clone(n);
        redraw_in(d, Arc::make_mut(n), names);
        changed |= *n != old;
    }
    changed
}

/// Draw the graphs in the art of symbols `symbols` again that draw a series with one of the
/// designs `names`: graphs of the symbols a paste added, after the paste kept the document's own
/// designs of those names. → the symbols whose art it drew again, with the art they had.
pub(crate) fn redraw_symbols_with_designs(
    d: &mut Document,
    symbols: &std::collections::BTreeSet<String>,
    names: &std::collections::BTreeSet<String>,
) -> Vec<(String, Arc<Node>)> {
    let mut redrawn = vec![];
    for i in 0..d.symbols.len() {
        let Some(s) = d.symbols.get(i).filter(|s| symbols.contains(&s.name) && holds(&s.art, names)) else { continue };
        let old = s.art.clone();
        let mut art = (*old).clone();
        redraw_in(d, &mut art, names);
        let Some(s) = d.symbols.get_mut(i) else { continue };
        s.art = Arc::new(art);
        // Instances' changes to parts the redraw replaced are dropped.
        let name = s.name.clone();
        crate::cmd::symboledit::follow_art_change(d, &name, &old);
        redrawn.push((name, old));
    }
    redrawn
}

/// The stored brushes of `d` with a graph in their art.
fn brushes_with_graphs(d: &Document) -> StoredArt {
    StoredArt::read_holding(d, "graph", |n| n.extras().graph.is_some())
}

/// Brush art `art` as the art of an open document is: with each clipping path on top, and its type measured in the fonts
/// there are. A brush is stored without the bounds of its type, and the plot of a graph can be placed by them.
pub(crate) fn measured_art(d: &Document, art: &Arc<Node>) -> Arc<Node> {
    let mut art = Arc::clone(art);
    Arc::make_mut(&mut art).put_clipping_paths(ClippingPathAt::Top);
    refresh_bounds_in(d, &mut art);
    art
}

/// Draw the graphs in the art of those stored brushes of `d` that `which` picks by name again that draw a series with
/// one of the designs `names`, and wrap the area type in that art around them within `wrap`, as [`put_in_brushes`]
/// does.
pub(crate) fn redraw_brushes_with_designs(d: &mut Document, names: &BTreeSet<String>, which: impl Fn(&str) -> bool, wrap: &mut WrapRefreshBudget) {
    if names.is_empty() {
        return;
    }
    let brushes = brushes_with_graphs(d);
    let mut changes = vec![];
    for (brush, _, art) in brushes.roots() {
        changes.push((which(brush) && holds(art, names)).then(|| {
            let was = measured_art(d, art);
            let mut now = Arc::clone(&was);
            redraw_in(d, Arc::make_mut(&mut now), names);
            (was, now)
        }));
    }
    put_in_brushes(d, brushes, changes, wrap);
}

/// Write the art that changed into `brushes`, the stored brushes of `d` as they were read. `changes` has the art before
/// the change and after it for each of the [`StoredArt::roots`], and `None` for art that stays. Area type wraps
/// around the objects that changed, within `wrap`. Art that takes more than is left of it keeps its wrap shapes, which
/// `wrap` records.
fn put_in_brushes(d: &mut Document, brushes: StoredArt, changes: Vec<Option<(Arc<Node>, Arc<Node>)>>, wrap: &mut WrapRefreshBudget) {
    let mut masks = WrappedMasks::default();
    let mut changes = changes.into_iter();
    let Ok(()) = brushes.edit(d, |_, _, art| {
        if let Some((was, now)) = changes.next().flatten() {
            *art = masks.resolved(&was, &now, wrap).unwrap_or_else(|_| {
                wrap.keep_shapes();
                now
            });
        }
        Ok::<(), Infallible>(())
    });
}

/// Rename design `old` to `new` in the graphs of the stored brushes' art, their art as it is.
fn rename_in_brushes(d: &mut Document, old: &str, new: &str) {
    let Ok(()) = brushes_with_graphs(d).edit(d, |_, _, art| {
        if names_in(art, old) {
            rename_in(Arc::make_mut(art), old, new);
        }
        Ok::<(), Infallible>(())
    });
}

/// Design names from param `key`: one name or a list of names.
fn names_param(p: &Value, key: &str, cmd: &str) -> Result<Option<Vec<String>>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::String(n)) => Ok(Some(vec![n.clone()])),
        Some(Value::Array(a)) if !a.is_empty() => a
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(|| bad(cmd, format!("`{key}` is a design name or a list of them"))))
            .collect::<Result<_>>()
            .map(Some),
        Some(_) => Err(bad(cmd, format!("`{key}` is a design name or a list of them"))),
    }
}

pub(super) fn design(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graph.design";
    for key in ["paste", "rename", "to"] {
        if p.get(key).is_some_and(|v| !v.is_string()) {
            return Err(bad(C, format!("`{key}` is a design name")));
        }
    }
    let taken = |s: &Session, name: &str| s.doc().is_ok_and(|st| st.doc.graph_designs.iter().any(|x| x.name == name));
    // New Design: the selected art, named `new` or "New Design" (numbered when that's taken).
    if let Some(v) = p.get("new") {
        let name = match v {
            Value::String(n) => GraphDesign::clean_name(n).ok_or_else(|| bad(C, "a design needs a name"))?,
            Value::Bool(true) | Value::Null => crate::cmd::unique_name("New Design", |n| taken(s, n)),
            _ => return Err(bad(C, "`new` is a design name, or true")),
        };
        if taken(s, &name) {
            return Err(bad(C, format!("there is already a design named `{name}`")));
        }
        if s.doc()?.doc.graph_designs.len() >= GraphDesign::MAX {
            return Err(bad(C, format!("a document keeps at most {} graph designs", GraphDesign::MAX)));
        }
        let art = crate::cmd::brushsym::selection_art(s, p, C)?.ok_or_else(|| bad(C, "select the art for the design"))?;
        if art.count_with_masks() > GraphDesign::MAX_NODES {
            return Err(bad(C, format!("a design holds at most {} objects", GraphDesign::MAX_NODES)));
        }
        // A graph saved as a design is kept as the art it draws.
        let art = GraphDesign::plain_art(&art);
        let saved = name.clone();
        let warnings = s.edit("New Design", |d, _| {
            let art = d.reid_with_connectors(&art);
            d.graph_designs.push(GraphDesign { name: saved.clone(), art: Arc::new(art) });
            refresh_graphs_using(d, &BTreeSet::from([saved]))
        })?;
        let mut out = json!({ "name": name });
        Imported::warn(&warnings, &mut out);
        return Ok(out);
    }
    // Rename: the graphs drawing the design follow it to its new name.
    if let Some(old) = str_param(p, "rename") {
        if !taken(s, old) {
            return Err(bad(C, format!("no design named `{old}`")));
        }
        let to = str_param(p, "to").and_then(GraphDesign::clean_name).ok_or_else(|| bad(C, "`to` is the design's new name"))?;
        if to == old {
            return Ok(json!({ "name": to }));
        }
        if taken(s, &to) {
            return Err(bad(C, format!("there is already a design named `{to}`")));
        }
        let (old, new) = (old.to_string(), to.clone());
        s.edit("Rename Design", |d, _| {
            if let Some(x) = d.graph_designs.iter_mut().find(|x| x.name == old) {
                x.name = new.clone();
            }
            let (mut graphs, mut masked) = (vec![], vec![]);
            d.walk(|n| {
                if n.extras().graph.as_deref().is_some_and(|g| names_design(g, &old)) {
                    graphs.push(n.id);
                }
                if n.extras().mask.as_deref().is_some_and(|m| names_in(&m.art, &old)) {
                    masked.push(n.id);
                }
            });
            for id in graphs {
                if let Some(g) = d.node_mut(id).and_then(|n| n.extras_if_any().and_then(|e| e.graph.as_deref_mut())) {
                    rename_series(g, &old, &new);
                }
            }
            // The graphs in opacity-mask art, in symbols' art, in pattern tiles and in brush art follow too, their art
            // as it is.
            for id in masked {
                if let Some(mask) = d.node_mut(id).and_then(|n| n.extras_if_any()).and_then(|e| e.mask.as_deref_mut()) {
                    rename_in(Arc::make_mut(&mut mask.art), &old, &new);
                }
            }
            for s in d.symbols.iter_mut().filter(|s| names_in(&s.art, &old)) {
                rename_in(Arc::make_mut(&mut s.art), &old, &new);
            }
            let original = d.pattern_edit.as_mut().and_then(|e| e.original.as_mut());
            for n in d.patterns.iter_mut().chain(original).flat_map(|p| p.art.iter_mut()).filter(|n| names_in(n, &old)) {
                rename_in(Arc::make_mut(n), &old, &new);
            }
            rename_in_brushes(d, &old, &new);
            Ok(())
        })?;
        return Ok(json!({ "name": to }));
    }
    if let Some(name) = str_param(p, "paste") {
        let art = s
            .doc()?
            .doc
            .graph_designs
            .iter()
            .find(|x| x.name == name)
            .map(|x| x.art.clone())
            .ok_or_else(|| bad(C, format!("no design named `{name}`")))?;
        let parent = s.doc()?.insertion_parent();
        let id = s.edit("Paste Design", |d, sel| {
            let mut n = d.reid_with_connectors(&art);
            n.keep_connector_routes();
            let id = n.id;
            d.insert(parent, usize::MAX, n)?;
            crate::cmd::intertwine::check_placed(d, &[id], C)?;
            sel.set([id]);
            Ok(id)
        })?;
        return Ok(json!({ "id": id.0 }));
    }
    if let Some(names) = names_param(p, "delete", C)? {
        let names: BTreeSet<String> = names.into_iter().collect();
        if let Some(n) = names.iter().find(|n| !taken(s, n)) {
            return Err(bad(C, format!("no design named `{n}`")));
        }
        let warnings = s.edit("Delete Design", |d, _| {
            d.graph_designs.retain(|x| !names.contains(&x.name));
            refresh_graphs_using(d, &names)
        })?;
        let mut out = Value::Null;
        Imported::warn(&warnings, &mut out);
        return Ok(out);
    }
    // Designs from a document loaded as a library: those the document has under the same name stay
    // as they are.
    if let Some(mut wanted) = names_param(p, "add", C)? {
        let lib = library_param(s, p, C)?.ok_or_else(|| bad(C, "missing `library`"))?;
        if let Some(n) = wanted.iter().find(|n| !lib.graph_designs.iter().any(|x| x.name == **n)) {
            return Err(bad(C, format!("no design named `{n}`")));
        }
        let mut seen = std::collections::HashSet::new();
        wanted.retain(|n| seen.insert(n.clone()));
        let (existing, added): (Vec<String>, Vec<String>) = wanted.into_iter().partition(|n| taken(s, n));
        let warnings = if added.is_empty() { vec![] } else { s.edit("New Design", |d, _| bring_in(d, &lib, &added))? };
        let mut out = json!({ "added": added, "existing": existing });
        Imported::warn(&warnings, &mut out);
        return Ok(out);
    }
    if let Some(lib) = library_param(s, p, C)? {
        return Ok(json!({ "designs": design_names(&lib) }));
    }
    // The list, with the designs that no graph names (Select Unused picks those).
    let d = &s.doc()?.doc;
    let unused = unused_designs(d, brushes_with_graphs(d).roots().map(|(_, _, art)| art));
    let mut out = json!({ "designs": design_names(d), "unused": unused });
    if let Some(libs) = libraries_json(s) {
        out["libraries"] = libs;
    }
    Ok(out)
}
