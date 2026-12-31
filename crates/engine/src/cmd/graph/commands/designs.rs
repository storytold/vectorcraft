//! Object › Graph › Design…, and the graphs that follow their designs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, GraphDesign, GraphSpec, Node, PatternDef, art_symbol_references};
use vectorcraft_graph::{
    design_names, draws_with, holds, names_design, names_in, redraw_in, refit_designs, regenerate, rename_in, rename_series, unused_designs,
};

use crate::cmd::clipboard::resources::{Imported, import_graph_designs};
use crate::cmd::inline::symbols_sized;
use crate::cmd::repeater::refresh_stored_inline_wrap;
use crate::cmd::swatchlib::{concealed_library_id, shown_library_id};
use crate::cmd::textwrap::{KEPT_SHAPES, WrapRefreshBudget};
use crate::cmd::typecmd::{refresh_bounds, refresh_bounds_for_first_frame};
use crate::cmd::{bad, ok, str_param};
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
/// graphs that already name a design the document lacked: one of `names`, or one their art uses.
/// The graphs in the art of the symbols that came in are drawn with the designs the document kept.
pub(super) fn bring_in(d: &mut Document, lib: &Document, names: &[String]) -> Result<Vec<String>> {
    let imported = import_graph_designs(lib, d, names)?;
    if !imported.added_designs.is_empty() {
        refresh_graphs(d, &imported.added_designs, &[], &BTreeSet::new(), &imported.added_patterns)?;
    }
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

/// Regenerate the graphs whose series use design `name` (it was added or removed), in the layers,
/// in opacity-mask art, in symbols' art and in pattern tiles.
fn refresh_graphs_using(d: &mut Document, name: &str) -> Result<()> {
    refresh_graphs(d, &BTreeSet::from([name.to_string()]), &[], &BTreeSet::new(), &BTreeSet::new())
}

/// Regenerate the graphs that draw a series with one of the designs `names`, in the layers, in
/// opacity-mask art, in symbols' art and in pattern tiles, except those in the subtrees of `skip`,
/// in the art of symbols `skip_symbols` and in the tiles of patterns `skip_patterns`. Area type in the
/// masks, symbols and tiles wraps around the graphs drawn again there. The end of the edit wraps the
/// type in the layers.
pub(crate) fn refresh_graphs(
    d: &mut Document,
    names: &BTreeSet<String>,
    skip: &[NodeId],
    skip_symbols: &BTreeSet<String>,
    skip_patterns: &BTreeSet<String>,
) -> Result<()> {
    let before = d.clone();
    let mut skipped = std::collections::HashSet::new();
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
    if refresh_stored_inline_wrap(&before, d, &mut WrapRefreshBudget::new()).is_err() {
        log::warn!("{KEPT_SHAPES}");
    }
    // The tiles that show the symbols drawn again. A pasted tile stays as it was copied.
    let (tiles, original_shows) = tiles_that_show(d, &shown);
    redrawn.extend(tiles.into_iter().filter(|p| !skip_patterns.contains(p)));
    fit_tiles(d, &redrawn, original_redrawn || original_shows);
    Ok(())
}

/// Fit the columns and markers of the graphs of `d` to their designs again, once the type of `before` was measured
/// again to give `d` and the type in the designs is wrapped ([`refit_designs`]). Area type in stored art wraps around
/// the graphs that changed, and inline graphics take the sizes of the symbols that did, which can change another
/// design. `wrap` wraps the type in the stored art of its second document that changed since its first and gives a
/// warning when type keeps the shapes it had. The caller wraps the type in the layers. Tiles with Size Tile to Art on
/// fit the graphs and the symbols in them that changed. → whether `d` changed, and the first warning.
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
    let (mut patterns, mut original, mut symbols) = (BTreeSet::new(), false, BTreeSet::new());
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let measured = d.clone();
        let Some(refitted) = refit_designs(fitted.as_ref().unwrap_or(before), d) else { break };
        changed = true;
        patterns.extend(refitted.patterns);
        original |= refitted.original;
        for (name, old) in refitted.symbols {
            crate::cmd::symboledit::follow_art_change(d, &name, &old);
            symbols.insert(name);
        }
        fitted = Some(d.clone());
        d.resolve_inline_art_with(&mut refresh_bounds_for_first_frame);
        let kept = wrap(&measured, d);
        warning = warning.or(kept);
    }
    let (tiles, original_shows) = tiles_that_show(d, &symbols);
    patterns.extend(tiles);
    fit_tiles(d, &patterns, original || original_shows);
    (changed, warning)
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

/// The pattern as canceling its editing brings it back.
fn original_tile(d: &Document) -> Option<&PatternDef> {
    d.pattern_edit.as_ref()?.original.as_ref()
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
        s.edit("New Design", |d, _| {
            let art = d.reid_with_connectors(&art);
            d.graph_designs.push(GraphDesign { name: saved.clone(), art: Arc::new(art) });
            refresh_graphs_using(d, &saved)
        })?;
        return Ok(json!({ "name": name }));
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
            // The graphs in opacity-mask art, in symbols' art and in pattern tiles follow too, their art as it is.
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
        // Each name once: a repeated one would regenerate the graphs using it again.
        let names: std::collections::BTreeSet<String> = names.into_iter().collect();
        if let Some(n) = names.iter().find(|n| !taken(s, n)) {
            return Err(bad(C, format!("no design named `{n}`")));
        }
        s.edit("Delete Design", |d, _| {
            d.graph_designs.retain(|x| !names.contains(&x.name));
            for name in &names {
                refresh_graphs_using(d, name)?;
            }
            Ok(())
        })?;
        return ok();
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
    // The list, with the designs no graph draws with (Select Unused picks those).
    let d = &s.doc()?.doc;
    let mut out = json!({ "designs": design_names(d), "unused": unused_designs(d) });
    if let Some(libs) = libraries_json(s) {
        out["libraries"] = libs;
    }
    Ok(out)
}
