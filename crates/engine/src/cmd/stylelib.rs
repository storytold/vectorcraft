//! Graphic style libraries (Window → Graphic Style Libraries, the Graphic Styles panel's library
//! button): read-only sets of graphic styles the library panel shows. The built-in libraries are
//! generated in [`vectorcraft_doc::style_libs`]; User Defined ones are the `.vcstyles` files in the
//! user library folder ([`Libraries`]), and Other Library… loads more from files.
//! `graphicStyle.addFromLibrary` copies styles into the document; `graphicStyle.saveLibrary`
//! writes the document's.

use std::cell::{LazyCell, OnceCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{Paint, cms};
use vectorcraft_doc::source::Source;
use vectorcraft_doc::style_libs::{self, STYLE_LIBRARIES, STYLES_EXT, builtin_style_library};
use vectorcraft_doc::swatches::{graph_paints, node_paints};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ArtTrees, ChangedMasks, ClippingPathAt, Document, GraphicStyle, Node, NodeKind, PatternDef, StyleLibrary,
    same_art_exactly,
};

use super::clipboard::resources::same_wrapped_now;
use super::graph::tile_fits_art;
use super::menucmds::squash;
use super::place::adopt::LackingNames;
use super::swatchlib::{
    FileData, LibraryFile, LibraryInfo, concealed_library_id, concealed_library_ids, names_param, shown_id, shown_library_id, stem,
};
use super::textwrap::AddedWrap;
use super::tile_fit::{may_fit_here, same_options};
use super::{CommandSpec, Result, Session, always, bad, checked_ids_param, cmd, has_doc, str_param, switch_or, text_param, unique_name};

mod brushes;
mod tiles;

use brushes::{Brushes, tile_key};
use tiles::{paired_tiles, rename_patterns, tile_patterns};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "graphicStyle.libraries",
            "Graphic Style Libraries",
            [],
            None,
            "{} → {libraries: [{id, name, category: \"builtIn\"|\"user\" (User Defined: the .vcstyles files in the user library folder, rescanned now)|\"loaded\" (graphicStyle.loadLibrary), count, path?}], userFolder} every graphic style library the library panel opens, in menu order",
            always,
            list
        ),
        cmd!(
            query "graphicStyle.library",
            "Graphic Style Library",
            [],
            None,
            "{library: id or name} → {id, name, category, styles: [{name, fill, stroke, strokeWidth, fills, strokes, effects: [effect id…], opacity, blend, isolate, knockout}] (as graphicStyle.list)}",
            always,
            get
        ),
        cmd!(
            "graphicStyle.addFromLibrary",
            "Add to Graphic Styles",
            ["Window", "Graphic Style Libraries"],
            None,
            "{library: id or name, name? | names?: [style names in the library] (default: all of it), apply?: false (also apply the first one to `ids` or the selection, as graphicStyle.apply; with nothing selected or targeted and no ids the next object drawn takes it, see appearance.newArt), add?: false (with apply: add its appearance on top, as Alt-click), ids? (with apply, an empty list is refused, as is a library without styles)} copy library styles into the document's Graphic Styles as one undo step (with the apply). A style the document already has (same name and look, whether or not its colors are linked to swatches) isn't added again. If it names a missing brush the library supplies under that name, the style is reused and the brush is restored in the same undo step. A name taken by another style gets a number (\"Halo 2\"). The patterns and brushes they paint with come along, the patterns their pattern tiles are painted with and the brushes those tiles' strokes use included, and each tile names them as the document does (a name taken by another pattern or swatch, by a missing pattern that the document's art, styles or swatches or the library's styles or pattern tiles name, by another brush, or by a missing brush that a document stroke names gets a number, including references in type paths, opacity masks, Shaper edits, graphic styles and the art of unused brushes, and a numbered pattern never gets the name of another pattern of the library, nor a numbered brush that of another brush its styles use; otherwise, one the document already has under any name is used as it is) → {library, added: [names in the document], existing: [names already there], applied?: name (applied to objects), newArt?: true (set for the next object drawn), warning?: a brush the styles use is in neither the library nor the document, so their strokes are drawn without it, or the type in a pattern keeps its saved Text Wrap shapes, warningDetails?: the same warnings as separate strings}",
            has_doc,
            add
        ),
        cmd!(
            "graphicStyle.saveLibrary",
            "Save Graphic Style Library…",
            ["Window", "Graphic Styles"],
            None,
            "{path?, names?: [style names] (default: all), name?: library name (default: the document's), user?: false (save into the user library folder, listed under User Defined)} save the document's graphic styles as a .vcstyles library (JSON: the styles, unlinked from swatches, and the patterns and brushes they paint with, the brushes their pattern tiles' strokes use included, with brush art unlinked from swatches and graphic styles and pattern brush tiles detached from their source swatches, and in brushSeedNames, by brush, the name that the random variation of a renamed brush starts from); refuses to save a style whose pattern tile or brush art holds an object other than a path, compound path or group (an image, type or a gradient mesh, for example), or uses another pattern, or a symbol or image in a 3D effect, Shaper edits included; whose pattern tile uses a swatch, or strokes with a brush the document doesn't have or a placed file's brush; or whose brush art uses another brush → {path, count, library?: id when saved to the user folder}; without path or user → {data: the file's text, count}",
            has_doc,
            save
        ),
        cmd!(
            "graphicStyle.loadLibrary",
            "Other Library…",
            ["Window", "Graphic Style Libraries"],
            None,
            "{path? | data?: file text | dataBase64?, name?: file name (default: the path's)} load a .vcstyles library, or the graphic styles of any document VectorCraft opens (see document.formats), for the library panel (Window → Graphic Style Libraries lists it until the app quits; a file of the user library folder, or a file with the same extension and bytes as one there, opens as that User Defined library; a .ai or EPS style painting with one of the file's gradients by name takes it at the style's angle, fitted to each object it is applied to, VectorCraft's own placement; a .ai or EPS whose style list names styles none of which can be read is refused with its import notes; a brush whose art graphicStyle.saveLibrary would refuse is left out, and adding its style warns when the document has no brush of that name) → {library: id, name, count, warnings: [import notes, those of what was left out first; path finds the files an SVG, DXF or DWG links to]}",
            always,
            load
        ),
    ]
}

impl LibraryFile for StyleLibrary {
    const EXTS: &'static [&'static str] = &[STYLES_EXT];
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String> {
        read_library(&String::from_utf8_lossy(bytes), stem)
    }
    fn name(&self) -> &str {
        &self.name
    }
}

/// The library in the `.vcstyles` file `text` (called `name` when it has no name), without the
/// brushes a library can't hold, and notes about what its pattern and brush art lost.
fn read_library(text: &str, name: &str) -> std::result::Result<(StyleLibrary, Vec<String>), String> {
    let (lib, lost) = vectorcraft_doc::lost::counting(|| {
        let mut lib = style_libs::read(text, name)?;
        brushes::tidy(&mut lib);
        Ok::<_, String>(lib)
    });
    Ok((lib?, lost.notes()))
}

/// User Defined and loaded graphic style libraries.
pub type Libraries = super::swatchlib::Libraries<StyleLibrary>;

fn builtin_info(b: &style_libs::BuiltinStyleLibrary) -> LibraryInfo {
    LibraryInfo { id: b.id.into(), name: b.name.into(), category: "builtIn" }
}

/// Every graphic style library, in menu order: built-in, User Defined, loaded.
pub fn libraries(s: &Session) -> Vec<LibraryInfo> {
    STYLE_LIBRARIES.iter().map(builtin_info).chain(s.style_libraries.infos().cloned()).collect()
}

/// Library `key` (an id, or a name in any case) with its info.
pub fn library(s: &Session, key: &str) -> Option<(LibraryInfo, Arc<StyleLibrary>)> {
    if let Some(found) = s.style_libraries.get(key) {
        return Some(found);
    }
    if let Some(found) = concealed_library_id(s, key).and_then(|id| s.style_libraries.get(&id)) {
        return Some(found);
    }
    if let Some(b) = STYLE_LIBRARIES.iter().find(|b| b.id == key) {
        return Some((builtin_info(b), builtin_style_library(key)?));
    }
    let id = libraries(s).into_iter().find(|l| l.name.eq_ignore_ascii_case(key))?.id;
    library(s, &id)
}

fn library_param(s: &Session, p: &Value, cmd: &str) -> Result<(LibraryInfo, Arc<StyleLibrary>)> {
    let key = str_param(p, "library").ok_or_else(|| bad(cmd, "missing `library` (see graphicStyle.libraries)"))?;
    library(s, key).ok_or_else(|| bad(cmd, format!("no graphic style library `{key}` (see graphicStyle.libraries)")))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    s.style_libraries.rescan();
    let concealed = concealed_library_ids(s, []);
    let libs: Vec<Value> = libraries(s)
        .into_iter()
        .map(|l| {
            let count = library(s, &l.id).map_or(0, |(_, lib)| lib.len());
            let (id, path) = (shown_id(&concealed, &l.id), s.style_libraries.shown_path(&l.id));
            json!({"id": id, "name": l.name, "category": l.category, "count": count, "path": path})
        })
        .collect();
    Ok(json!({ "libraries": libs, "userFolder": s.style_libraries.shown_user_dir() }))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let (info, lib) = library_param(s, p, "graphicStyle.library")?;
    let styles: Vec<Value> = lib.styles.iter().map(super::style::style_json).collect();
    Ok(json!({"id": shown_library_id(s, &info.id), "name": info.name, "category": info.category, "styles": styles}))
}

/// What a command that adds library styles to a document keeps from one style to the next.
struct Adding {
    /// Library pattern name → its name in the document, filled in as they come.
    patterns: HashMap<String, String>,
    /// The names that a pattern does not get although the document has none of them
    /// ([`missing_patterns`]), looked up before the first pattern is added.
    missing: OnceCell<BTreeSet<String>>,
    /// Wraps the type in the patterns added.
    wrap: AddedWrap,
}

/// The names that the art, styles and swatches of `d` give for patterns it does not have, and the styles and
/// pattern tiles of `lib` for patterns the library does not have.
fn missing_patterns(d: &Document, lib: &StyleLibrary) -> BTreeSet<String> {
    let mut of_lib = Document::new(1.0, 1.0);
    of_lib.swatches = Vec::new().into();
    of_lib.graphic_styles = lib.styles.clone().into();
    of_lib.patterns = lib.patterns.clone();
    let mut missing = LackingNames::of(d, &vectorcraft_brush::library(d)).patterns;
    missing.extend(LackingNames::of(&of_lib, &[]).patterns);
    missing
}

/// Pattern `name` of `lib` in `d`, with the patterns its tile is painted with brought along: for each of them the
/// document's own when it has the same pattern (under any name), else the library's added ([`add_library_pattern`])
/// under a free name ([`free_pattern_name`]). All the names are chosen before a tile is added, so each tile that comes
/// in names the patterns as `d` does. Returns the name that the pattern has in `d`.
fn bring_pattern(d: &mut Document, lib: &StyleLibrary, name: &str, brushes: &mut Brushes, adding: &mut Adding) -> String {
    let (mut wanted, mut at, mut new) = (vec![name], 0, vec![]);
    while let Some(&name) = wanted.get(at) {
        at += 1;
        if adding.patterns.contains_key(name) {
            continue;
        }
        let Some(def) = lib.pattern(name) else {
            adding.patterns.insert(name.to_string(), name.to_string());
            continue;
        };
        let placed = if let Some(same) = matching_pattern(d, lib, def, brushes) {
            restore_tiles(d, lib, same, def, brushes);
            same.name.clone()
        } else {
            wanted.extend(tile_patterns(&def.art));
            let free = free_pattern_name(d, lib, name, adding);
            new.push((def, free.clone()));
            free
        };
        adding.patterns.insert(name.to_string(), placed);
    }
    for (def, name) in new {
        add_library_pattern(d, def, name, brushes, adding);
    }
    adding.patterns.get(name).map_or_else(|| name.to_string(), String::clone)
}

/// `name`, or `name` with a number when it belongs to a pattern or swatch of `d`, to a missing pattern
/// ([`Adding::missing`]) or to a library pattern that comes in with this one. The numbered name is not that of another
/// pattern of `lib`.
fn free_pattern_name(d: &Document, lib: &StyleLibrary, name: &str, adding: &Adding) -> String {
    let missing = adding.missing.get_or_init(|| missing_patterns(d, lib));
    let given = |n: &str| adding.patterns.values().any(|given| given == n);
    let of_another = |n: &str| n != name && lib.pattern(n).is_some();
    unique_name(name, |n| d.pattern(n).is_some() || d.swatch_name_taken(n) || missing.contains(n) || given(n) || of_another(n))
}

/// Add library pattern `def` to `d` as `name`, its type wrapped. Its tile names patterns as [`Adding::patterns`] does,
/// and the brushes its strokes use, which are brought along, as `d` does ([`Brushes::bring_tile`]). Objects of the tile
/// that share an opacity mask share one copy of it.
fn add_library_pattern(d: &mut Document, def: &PatternDef, name: String, brushes: &mut Brushes, adding: &mut Adding) {
    let mut def = def.clone();
    rename_patterns(&mut def.art, &|name| adding.patterns.get(name).filter(|placed| placed.as_str() != name).cloned());
    brushes.bring_tile(&mut def.art);
    let mut art = copy_tile_art(d, &def.art);
    // A library read from a file holds type without its layout.
    let mut masks = ChangedMasks::default();
    art.iter_mut().for_each(|n| super::typecmd::refresh_bounds_in_with(d, n, &mut masks));
    super::patterncmds::add_pattern(d, PatternDef { name: name.clone(), art, ..def });
    adding.wrap.resolve(d, |d, art| d.patterns.iter_mut().filter(|p| p.name == name).flat_map(|p| p.art.iter_mut()).for_each(art));
}

/// Restore the missing brushes that the strokes of the document's tile `p`, which matches library tile `def`, and of
/// the tiles it is painted with use ([`Brushes::restore_tile`]).
fn restore_tiles(d: &Document, lib: &StyleLibrary, p: &PatternDef, def: &PatternDef, brushes: &mut Brushes) {
    for tile in paired_tiles(d, lib, p, def, &|_, _| true).into_iter().flatten() {
        brushes.restore_tile(&tile.art);
    }
}

fn copy_tile_art(d: &mut Document, art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    d.reid_stored_parts(art).into_iter().map(Arc::new).collect()
}

/// `tile` as a library holds it: detached from its drawing and unlinked from the swatches and graphic
/// styles of `doc`, wherever each clip keeps its clipping path and whatever ids the objects have
/// ([`vectorcraft_doc::comparable_art`]).
fn comparable_tile(tile: &[Arc<Node>], doc: Option<&Document>) -> ArtTrees {
    let mut d = Document::new(1.0, 1.0);
    let trees = ArtTrees::of(tile).map_roots(|tile| {
        // Fitted text binds to the first sibling with the stored id in the original order, so the clipping
        // paths move after a copy.
        let bound = clipping_paths_on_top(&copy_tile_art(&mut Document::new(1.0, 1.0), tile));
        // The objects are numbered again, in one order wherever the clipping paths were: a connector names
        // its objects by id, also those in another object of the tile.
        copy_tile_art(&mut d, &bound)
    });
    trees.map(|tree, root| {
        // The art of a mask is a tree of its own, and shows spot inks as a mask does. A connector in it
        // stays bound to objects of that art, as in a copy of the mask.
        let copy = if root {
            let mut copy = Node::clone(&tree);
            style_libs::unlink_art_with_inks(&mut copy, doc);
            copy
        } else {
            let mut copy = d.reid_with_connectors(&tree);
            copy.put_clipping_paths_with(ClippingPathAt::Top, &mut ChangedMasks::default());
            style_libs::unlink_mask_art_with_inks(&mut copy, doc);
            copy
        };
        Arc::new(vectorcraft_doc::comparable_art(&copy))
    })
}

/// `art` with each clip's clipping path on top, for comparison: a library file keeps it first.
fn clipping_paths_on_top(art: &[Arc<Node>]) -> Vec<Arc<Node>> {
    let mut art = art.to_vec();
    let mut masks = ChangedMasks::default();
    for root in &mut art {
        Arc::make_mut(root).put_clipping_paths_with(ClippingPathAt::Top, &mut masks);
    }
    art
}

fn same_tile_art(d: &Document, have: &[Arc<Node>], wanted: &[Arc<Node>]) -> bool {
    comparable_tile(have, Some(d)).same(&comparable_tile(wanted, None))
}

/// Compare the options and the artwork a library adds after the artwork is detached from its drawing,
/// with the brushes its strokes use compared by [`Brushes::match_tile_names`]. Search for matching
/// artwork with its original IDs first, then compare normalized artwork if no exact match exists, and
/// last the artwork with both sides wrapped in the fonts now ([`same_wrapped_now`]).
/// The patterns of `lib` that the tile is painted with match in the same way, whatever their names
/// ([`paired_tiles`]). A tile whose missing brush the library would restore matches only when no other tile does, as
/// the brush comes back for every stroke that names it. A tile that is another because the document
/// fitted it to its art ([`may_fit_here`]) matches only when no tile with the same rectangle does.
fn matching_pattern<'a>(d: &'a Document, lib: &StyleLibrary, def: &PatternDef, brushes: &Brushes) -> Option<&'a PatternDef> {
    matching_among(d, lib, def, brushes, false).or_else(|| matching_among(d, lib, def, brushes, true))
}

/// [`matching_pattern`] among the patterns of `d` with the rectangle of `def`, or with `fitted` among those whose
/// tile is another because `d` fitted it to its art. Measuring the art of a tile copies the document, so only a
/// tile with the same art is measured.
fn matching_among<'a>(d: &'a Document, lib: &StyleLibrary, def: &PatternDef, brushes: &Brushes, fitted: bool) -> Option<&'a PatternDef> {
    let same = |p: &PatternDef| if fitted { may_fit_here(d, p, def) } else { same_options(p, def) };
    let fits = |p: &PatternDef| (!fitted || tile_fits_art(d, p)) && same_painted_tiles(d, lib, p, def, brushes);
    let restores =
        |p: &PatternDef| paired_tiles(d, lib, p, def, &|_, _| true).is_some_and(|tiles| tiles.iter().any(|t| brushes.restores_tile(&t.art)));
    let wanted_key = tile_key(&def.art);
    let wanted_art = LazyCell::new(|| comparable_tile(&wanted_key, None));
    let (lacking, whole): (Vec<&PatternDef>, Vec<&PatternDef>) = d
        .patterns
        .iter()
        .filter(|p| p.art.len() == def.art.len() && same(p))
        .filter(|p| brushes.match_tile_names(&p.art, &def.art))
        .partition(|p| restores(p));
    [whole, lacking].into_iter().find_map(|tiles| {
        let exact = tiles.iter().find(|p| same_art_exactly(&tile_key(&p.art), &wanted_key) && fits(p));
        exact
            .or_else(|| tiles.iter().find(|p| comparable_tile(&tile_key(&p.art), Some(d)).same(&wanted_art) && fits(p)))
            .or_else(|| tiles.iter().find(|p| same_wrapped_now(&tile_key(&p.art), &wanted_key, |a, b| same_tile_art(d, a, b)) && fits(p)))
            .copied()
    })
}

/// Does the document's tile `p` match library tile `def`, as [`matching_pattern`] compares them?
fn same_tile(d: &Document, lib: &StyleLibrary, p: &PatternDef, def: &PatternDef, brushes: &Brushes) -> bool {
    same_own_tile(d, p, def, brushes) && same_painted_tiles(d, lib, p, def, brushes)
}

/// Do the tiles of `d` that tile `p` is painted with match those of `lib` that library tile `def` is painted with
/// ([`paired_tiles`])?
fn same_painted_tiles(d: &Document, lib: &StyleLibrary, p: &PatternDef, def: &PatternDef, brushes: &Brushes) -> bool {
    paired_tiles(d, lib, p, def, &|p, def| same_own_tile(d, p, def, brushes)).is_some()
}

/// [`same_tile`] for the tile itself, whatever patterns it is painted with.
fn same_own_tile(d: &Document, p: &PatternDef, def: &PatternDef, brushes: &Brushes) -> bool {
    let same = same_options(p, def);
    if p.art.len() != def.art.len() || !(same || may_fit_here(d, p, def)) || !brushes.match_tile_names(&p.art, &def.art) {
        return false;
    }
    let (have, wanted) = (tile_key(&p.art), tile_key(&def.art));
    let same_art =
        same_art_exactly(&have, &wanted) || same_tile_art(d, &have, &wanted) || same_wrapped_now(&have, &wanted, |a, b| same_tile_art(d, a, b));
    same_art && (same || tile_fits_art(d, p))
}

/// Library style `g` as a document style: its patterns brought along, the `brushes` its strokes and
/// pattern tiles use too, and a free name and id.
fn adopt(d: &mut Document, lib: &StyleLibrary, g: &GraphicStyle, brushes: &mut Brushes, adding: &mut Adding) -> GraphicStyle {
    let mut g = g.clone();
    for it in &mut g.appearance.items {
        if let Paint::Pattern { pattern, .. } = it.paint_mut() {
            *pattern = bring_pattern(d, lib, pattern, brushes, adding);
        }
    }
    brushes.bring(&mut g);
    g.name = unique_name(&g.name, |n| d.graphic_style(n).is_some());
    g.id = d.next_graphic_style_id();
    g
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graphicStyle.addFromLibrary";
    let (info, lib) = library_param(s, p, C)?;
    let (apply, add) = (switch_or(p, "apply", false, C)?, switch_or(p, "add", false, C)?);
    let ids_given = p.get("ids").is_some_and(|v| !v.is_null());
    if ids_given {
        checked_ids_param(s, p, "ids", C)?;
    }
    if apply {
        // Objects that can't take a style, and `ids` that name none, are refused before any style is added.
        let targets = super::appearance::edit_targets(s, &if ids_given { json!({"ids": p["ids"]}) } else { json!({}) }, C)?;
        if ids_given && super::appearance::rowless_series_marks(&s.doc()?.doc, &targets).is_empty() {
            return Err(bad(C, "no such objects"));
        }
    }
    let mut names = names_param(p, C)?;
    names.extend(text_param(p, "name", C)?.map(str::to_string));
    if let Some(n) = names.iter().find(|n| lib.style(n).is_none()) {
        return Err(bad(C, format!("no graphic style `{n}` in `{}`", lib.name)));
    }
    let mut picked: Vec<&GraphicStyle> =
        if names.is_empty() { lib.styles.iter().collect() } else { names.iter().filter_map(|n| lib.style(n)).collect() };
    // Each once, in the order asked for.
    let mut seen = HashSet::new();
    picked.retain(|g| seen.insert(g.name.as_str()));
    if apply && picked.is_empty() {
        return Err(bad(C, format!("`{}` has no graphic styles to apply", lib.name)));
    }
    let undo_before = s.doc()?.history.undo.len();
    let colors = super::colormgmt::doc_cms(&s.doc()?.doc);
    let (placed, changed, kept_shapes) = cms::with_active(colors, || add_plain(s, &lib, &picked))?;
    let mut out = json!({
        "library": shown_library_id(s, &info.id),
        "added": placed.iter().filter(|(_, added)| *added).map(|(name, _)| name).collect::<Vec<_>>(),
        "existing": placed.iter().filter(|(_, added)| !*added).map(|(name, _)| name).collect::<Vec<_>>(),
    });
    let missing = brushes::missing(&s.doc()?.doc, placed.iter().map(|(name, _)| name.as_str()));
    let missing = missing.iter().map(|b| format!("The brush `{b}` is missing, so the strokes that use it are drawn without it"));
    // A style the document has can still bring back its missing brush from the library.
    let lost = if changed { s.style_libraries.notes(&info.id) } else { &[] };
    let warnings: Vec<String> = lost.iter().cloned().chain(missing).chain(kept_shapes.map(str::to_string)).collect();
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    if let Some((name, _)) = placed.first().filter(|_| apply) {
        let mut params = json!({"name": name, "add": add});
        if ids_given {
            params["ids"] = p["ids"].clone();
        }
        if s.execute("graphicStyle.apply", &params)?["newArt"] == true {
            // Nothing selected: the next object drawn takes the style.
            out["newArt"] = json!(true);
        } else {
            // Adding and applying undo together.
            squash(s, undo_before, "Add to Graphic Styles");
            out["applied"] = json!(name);
        }
    }
    Ok(out)
}

/// The names of styles in the document, with whether each was added.
type PlacedStyles = Vec<(String, bool)>;

/// The names of the styles `picked` of `lib` in the document, with whether each was added, whether a
/// style or a brush was added, and the warning when type in the patterns added keeps its wrap shapes.
fn add_plain(s: &mut Session, lib: &StyleLibrary, picked: &[&GraphicStyle]) -> Result<(PlacedStyles, bool, Option<&'static str>)> {
    let d = &s.doc()?.doc;
    let mut brushes = Brushes::new(d, lib, picked);
    let (existing, renamed) = loop {
        let previous = brushes.count();
        brushes.start_matching();
        let existing: Vec<_> = picked.iter().map(|g| reusable_plain_style(d, lib, &brushes, g)).collect();
        // Restore the names reused styles already reference before assigning brushes to new styles.
        for (style, name) in picked.iter().zip(&existing) {
            let Some(have) = name.as_deref().and_then(|name| d.graphic_style(name)) else { continue };
            brushes.restore(have);
            for (pattern, kept) in style.patterns().zip(have.patterns()) {
                if let Some(def) = lib.pattern(pattern)
                    && let Some(tile) = d.pattern(kept)
                {
                    restore_tiles(d, lib, tile, def, &mut brushes);
                }
            }
        }
        // Restore brushes in matching tiles and record the tiles for adoption, with those that the tiles that come in
        // are painted with.
        let to_add = picked.iter().zip(&existing).filter(|(_, name)| name.is_none());
        let mut wanted: Vec<&str> = to_add.flat_map(|(style, _)| style.patterns()).collect();
        let (mut renamed, mut looked_up, mut at) = (HashMap::new(), HashSet::new(), 0);
        while let Some(&pattern) = wanted.get(at) {
            at += 1;
            if !looked_up.insert(pattern) {
                continue;
            }
            let Some(def) = lib.pattern(pattern) else { continue };
            if let Some(tile) = matching_pattern(d, lib, def, &brushes) {
                restore_tiles(d, lib, tile, def, &mut brushes);
                renamed.insert(pattern.to_string(), tile.name.clone());
            } else {
                wanted.extend(tile_patterns(&def.art));
            }
        }
        // A brush restored in this round can change which brush a style matched before varies as the library's does.
        if brushes.count() == previous && !brushes.drop_unmatched() {
            break (existing, renamed);
        }
    };
    if existing.iter().all(Option::is_some) && !brushes.has_additions() {
        return Ok((existing.into_iter().flatten().map(|name| (name, false)).collect(), false, None));
    }
    s.edit("Add to Graphic Styles", |d, _| {
        let mut adding = Adding { patterns: renamed, missing: OnceCell::new(), wrap: AddedWrap::new() };
        let placed = picked
            .iter()
            .zip(existing)
            .map(|(g, existing)| {
                if let Some(name) = existing {
                    return (name, false);
                }
                let new = adopt(d, lib, g, &mut brushes, &mut adding);
                let name = new.name.clone();
                d.graphic_styles.push(new);
                (name, true)
            })
            .collect::<PlacedStyles>();
        brushes.store(d);
        Ok((placed, true, adding.wrap.note()))
    })
}

/// A style can keep matching tiles and brushes, including a missing brush the library can restore by name.
fn reusable_plain_style(d: &Document, lib: &StyleLibrary, brushes: &Brushes, style: &GraphicStyle) -> Option<String> {
    let name = unique_name(&style.name, |name| d.graphic_style(name).is_some_and(|have| !matches_plain_style(d, lib, brushes, have, style)));
    d.graphic_style(&name).map(|_| name)
}

/// Does the document's style `have` look like library style `style`? `have` is compared as a library holds it
/// ([`GraphicStyle::standalone_with_inks`]), so its links to swatches make no difference. Call it with the document's
/// color settings active.
fn matches_plain_style(d: &Document, lib: &StyleLibrary, brushes: &Brushes, have: &GraphicStyle, style: &GraphicStyle) -> bool {
    let mut candidate = style.clone();
    for (item, have_item) in candidate.appearance.items.iter_mut().zip(&have.appearance.items) {
        let Paint::Pattern { pattern, .. } = item.paint_mut() else { continue };
        let Some(def) = lib.pattern(pattern) else { continue };
        let Paint::Pattern { pattern: kept, .. } = have_item.paint() else { return false };
        if !d.pattern(kept).is_some_and(|p| same_tile(d, lib, p, def, brushes)) {
            return false;
        }
        pattern.clone_from(kept);
    }
    brushes.match_names(&mut candidate, have) && have.standalone_with_inks(Some(d)).same_look(&candidate)
}

/// The styles `names` of `d` (empty: all of them) as a library named `name` with the brushes they use, made with the
/// color settings of `d`, and the names of the brushes it can't hold ([`brushes::fill_in`]).
fn library_of(d: &Document, names: &[String], name: String, cmd: &str) -> Result<(StyleLibrary, Vec<String>)> {
    cms::with_active(super::colormgmt::doc_cms(d), || {
        let mut lib = StyleLibrary::from_document(d, names, name).map_err(|e| bad(cmd, e))?;
        let left_out = brushes::fill_in(&mut lib, d);
        Ok((lib, left_out))
    })
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graphicStyle.saveLibrary";
    let st = s.doc()?;
    let name = text_param(p, "name", C)?.map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| st.save_stem(), str::to_string);
    let names = names_param(p, C)?;
    let (lib, left_out) = library_of(&st.doc, &names, name, C)?;
    if let Some(brush) = left_out.first()
        && let Some(style) = brushes::style_using(&lib, brush)
    {
        return Err(bad(
            C,
            format!("graphic style `{}` uses brush `{brush}` with artwork the library cannot keep. Save the drawing to keep the brush.", style.name),
        ));
    }
    // The library has the tile art, but its file bytes live elsewhere in the document.
    if let Some(tile) = lib.patterns.iter().find(|tile| pattern_tile_uses_files(tile))
        && let Some(style) = lib.styles.iter().find(|style| style.patterns().any(|pattern| pattern == tile.name))
    {
        return Err(bad(
            C,
            format!(
                "Graphic style `{}` uses pattern tile `{}`, which contains an image or placed document. Save the drawing to keep the tile's artwork.",
                style.name, tile.name
            ),
        ));
    }
    const RECOVERY: &str = "Save the drawing to keep the tile artwork.";
    check_tile_brushes(&lib, C, RECOVERY)?;
    check_library_tiles(&lib, C, RECOVERY)?;
    let mut out = json!({ "count": lib.len() });
    let files = super::fileio::DataFiles::of(s, C);
    s.style_libraries.write(p, &lib.name, STYLES_EXT, FileData::Text(style_libs::write(&lib)), &mut out, &files)?;
    if style_libs::draws_differently_in_earlier_apps(&lib) {
        out["warnings"] = json!([EARLIER_APPS_DIFFER]);
    }
    Ok(out)
}

/// The warning for a library [`style_libs::draws_differently_in_earlier_apps`] is true for.
const EARLIER_APPS_DIFFER: &str = "a Pucker & Bloat amount is past 100%: VectorCraft 0.27 and earlier move the anchors of this library's styles half as far, and slope Scribble lines the other way";

fn pattern_tile_uses_files(tile: &PatternDef) -> bool {
    tile.art.iter().any(|root| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |node| {
            found |= matches!(node.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_));
        });
        found
    })
}

/// Do `warnings` hold the file's own note that its listed graphic styles couldn't be read? A placed
/// EPS file's note, which comes in prefixed, doesn't count.
fn styles_unread(warnings: &[String]) -> bool {
    warnings.iter().any(|w| w == vectorcraft_eps::STYLES_UNREAD)
}

/// Does `paint` name a swatch or a pattern?
fn names_paint(paint: &Paint) -> bool {
    match paint {
        Paint::Solid { swatch, .. } => swatch.is_some(),
        Paint::Gradient(gradient) => gradient.swatch.is_some() || gradient.gradient.stops.iter().any(|stop| stop.swatch.is_some()),
        Paint::Pattern { .. } => true,
        Paint::None => false,
    }
}

/// Does `look` use a brush of a placed file, or a symbol or image in its effects?
fn look_needs_document(look: &Appearance) -> bool {
    brushes::effects_need_document(look)
        || look.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some() && stroke.brush_placement.is_some()))
}

/// Refuse to save a library whose pattern tiles stroke with a brush it doesn't hold. A file loaded
/// as a library keeps such a tile: adding its style warns that the brush is missing.
fn check_tile_brushes(lib: &StyleLibrary, cmd: &str, recovery: &str) -> Result<()> {
    let held: Vec<&str> = lib.brushes.iter().filter_map(|b| b.get("name").and_then(Value::as_str)).collect();
    for tile in &lib.patterns {
        if let Some(brush) = brushes::missing_tile_brush(&tile.art, &held)
            && let Some(style) = lib.styles.iter().find(|style| style.patterns().any(|pattern| pattern == tile.name))
        {
            return Err(bad(
                cmd,
                format!("graphic style `{}` uses pattern tile `{}` with missing brush `{brush}`. {recovery}", style.name, tile.name),
            ));
        }
    }
    Ok(())
}

/// A style library stores vector tiles without separate artwork and paint resources. The tiles'
/// objects, their Shaper recipe looks and the paints their graphs keep are all checked for them.
/// The imported document still owns those resources; refuse a library that would lose them.
fn check_library_tiles(lib: &StyleLibrary, cmd: &str, recovery: &str) -> Result<()> {
    for tile in &lib.patterns {
        let Some(style) = lib.styles.iter().find(|style| style.patterns().any(|pattern| pattern == tile.name)) else { continue };
        let mut unsupported = false;
        for node in &tile.art {
            vectorcraft_doc::swatches::walk_with_masks(node, &mut |part| {
                unsupported |= !matches!(part.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
                    || node_paints(part).chain(graph_paints(part)).any(names_paint)
                    || look_needs_document(&part.appearance)
                    || brushes::recipe_looks(part).any(|look| look.items.iter().any(|item| names_paint(item.paint())) || look_needs_document(look));
            });
        }
        if unsupported {
            return Err(bad(
                cmd,
                format!("graphic style `{}` uses pattern tile `{}` with artwork the library cannot keep. {recovery}", style.name, tile.name),
            ));
        }
    }
    Ok(())
}

fn load(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graphicStyle.loadLibrary";
    let mut warnings = vec![];
    let (info, lib) = s.style_libraries.load(p, C, |held, file| {
        // A library file, or a document whose graphic styles become the library. A file left on disk
        // is a document.
        let text = (!matches!(held, Source::File(_))).then_some(held.head()).and_then(|bytes| std::str::from_utf8(bytes).ok());
        match text.filter(|t| style_libs::sniff(t)) {
            Some(t) => {
                let (library, notes) = read_library(t, stem(file)).map_err(|e| bad(C, e))?;
                warnings = notes;
                Ok(library)
            }
            None => {
                let mut loaded = super::fileio::load_library_document(file, held, p, C)?;
                if loaded.preview_only {
                    return Err(bad(C, "only this Affinity file's embedded preview could be read; use File › Open to see it with its warning"));
                }
                let check_tiles = !loaded.restored
                    && (matches!(loaded.format.id, "ai" | "ait" | "eps" | "ps")
                        || (loaded.format.id == "pdf" && loaded.editor_copy)
                        || vectorcraft_pdf::is_postscript(held.head()));
                if check_tiles && let Some(warning) = loaded.warnings.iter().find(|warning| vectorcraft_eps::is_graphic_style_tile_loss(warning)) {
                    return Err(bad(C, warning.clone()));
                }
                // Its listed styles couldn't be read: the document's are the default ones.
                if styles_unread(&loaded.warnings) {
                    return Err(bad(C, format!("no graphic styles could be read from `{file}`: {}", loaded.warnings.join("; "))));
                }
                // A style whose brush, or whose tile's brush, is left out still loads; adding it warns
                // that the brush is missing.
                let (mut library, _) = library_of(&loaded.doc, &[], stem(file).to_string(), C)?;
                if check_tiles {
                    check_library_tiles(&library, C, "Open the source file as a document to use this style.")?;
                }
                cms::with_active(super::colormgmt::doc_cms(&loaded.doc), || {
                    for node in library.patterns.iter_mut().flat_map(|p| &mut p.art) {
                        style_libs::unlink_art_with_inks(Arc::make_mut(node), Some(&loaded.doc));
                    }
                });
                warnings = loaded.take_library_notes();
                Ok(library)
            }
        }
    })?;
    Ok(json!({"library": shown_library_id(s, &info.id), "name": info.name, "count": lib.len(), "warnings": warnings}))
}

#[cfg(test)]
mod tests {
    use super::{Brushes, check_library_tiles, check_tile_brushes, matches_plain_style, matching_pattern, style_libs, styles_unread};
    use craft_geom::{Point, Rect};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{
        Appearance, AppearanceItem, CharStyle, Document, GraphicStyle, Node, NodeId, NodeKind, OpacityMask, PatternDef, StrokeLayer, StyleLibrary,
        TextObject,
    };
    use vectorcraft_eps::STYLES_UNREAD;

    #[test]
    fn library_patterns_match_measured_type_but_not_other_text() {
        let text = |id, content, measured| {
            let mut t = TextObject::point(Point::ZERO, content, CharStyle::default());
            if measured {
                t.cached_bounds = Some(Rect::new(0.0, 0.0, 20.0, 10.0));
            }
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        let pattern = PatternDef::new("Letters", vec![text(10, "Hi", false)]);
        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(PatternDef { name: "Measured".into(), art: vec![text(20, "Hi", true)], ..pattern.clone() });
        let style = |name| {
            let mut appearance = Appearance::default();
            appearance.set_fill(vectorcraft_doc::pattern::pattern_paint(name));
            GraphicStyle::new("Letters", appearance)
        };
        let wanted = style("Letters");
        let have = style("Measured");
        let mut lib = StyleLibrary { patterns: vec![pattern], ..Default::default() };
        let brushes = Brushes::new(&d, &lib, &[]);
        assert_eq!(matching_pattern(&d, &lib, &lib.patterns[0], &brushes).map(|p| p.name.as_str()), Some("Measured"));
        assert!(matches_plain_style(&d, &lib, &brushes, &have, &wanted));

        lib.patterns[0].art = vec![text(30, "Bye", false)];
        let brushes = Brushes::new(&d, &lib, &[]);
        assert!(matching_pattern(&d, &lib, &lib.patterns[0], &brushes).is_none());
        assert!(!matches_plain_style(&d, &lib, &brushes, &have, &wanted));
    }

    /// The objects of a style's pattern that share an opacity mask share one copy of it in the document,
    /// whatever its size. The type in the mask, which a library stores without its layout, is laid out in this
    /// copy.
    #[test]
    fn the_objects_of_a_style_pattern_share_one_copy_of_their_opacity_mask() {
        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        let letters = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        let letters = Node::new(NodeId(2), NodeKind::Text(Box::new(letters)));
        let group = Node::group(NodeId(1), [letters].into_iter().chain((3..1001).map(square)).map(Arc::new).collect());
        let mask = Some(Box::new(OpacityMask::new(group, true)));
        let tile = (1001..1253).map(|id| Arc::new(square(id).with_mask(mask.clone()))).collect();
        let mut appearance = Appearance::default();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Marks"));
        let lib = StyleLibrary {
            styles: vec![GraphicStyle::new("Marked", appearance)],
            patterns: vec![PatternDef::new("Marks", tile)],
            ..Default::default()
        };
        let mut s = crate::Session::new();
        s.execute("file.new", &serde_json::json!({"width": 200, "height": 100})).unwrap();

        super::add_plain(&mut s, &lib, &[&lib.styles[0]]).unwrap();
        let art = &s.doc().unwrap().doc.pattern("Marks").unwrap().art;
        let masks: Vec<&Arc<Node>> = art.iter().map(|n| &n.extras().mask.as_ref().unwrap().art).collect();
        assert_eq!(masks.len(), 252);
        for mask in &masks {
            assert!(Arc::ptr_eq(mask, masks[0]));
        }
        let NodeKind::Text(letters) = &masks[0].children().unwrap()[0].kind else { panic!("the mask keeps its type") };
        assert!(letters.cached_bounds.is_some_and(|b| b.width() > 0.0), "{:?}", letters.cached_bounds);
    }

    /// A tile that strokes with a brush the library doesn't hold stops only the save: the check a
    /// loaded `.ai` or EPS file's tiles get lets it through, and still refuses art a library can't keep.
    #[test]
    fn a_missing_tile_brush_stops_the_save_and_not_the_load() {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some("Absent Nib".into());
        let look = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
        let square = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(2.0, 2.0, 18.0, 18.0)), look);
        let mut appearance = Appearance::default();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Hatch"));
        let mut lib = StyleLibrary {
            styles: vec![GraphicStyle::new("Hatched", appearance)],
            patterns: vec![PatternDef::new("Hatch", vec![Arc::new(square)])],
            ..Default::default()
        };
        let refusal = |result: super::Result<()>| result.unwrap_err().to_string();

        check_library_tiles(&lib, "graphicStyle.loadLibrary", "").expect("the file loads without the tile's brush");
        let error = refusal(check_tile_brushes(&lib, "graphicStyle.saveLibrary", ""));
        assert!(error.contains("`Hatched` uses pattern tile `Hatch` with missing brush `Absent Nib`"), "{error}");

        let text = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        lib.patterns[0].art.push(Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text)))));
        let error = refusal(check_library_tiles(&lib, "graphicStyle.loadLibrary", ""));
        assert!(error.contains("`Hatch` with artwork the library cannot keep"), "{error}");
    }

    /// A library file keeps a tile's clipping path first, and the document keeps it on top: the
    /// pattern read back is still the document's. One that another object clips is not.
    #[test]
    fn a_library_pattern_matches_the_documents_with_its_clipping_path_on_top() {
        use craft_geom::shapes;

        let square = |id, size| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
        let clip = |by: usize| {
            let mut members = [square(1, 80.0), square(2, 40.0)];
            members[by].set_clipping_path(true);
            let mut clip = Node::group(NodeId(3), members.into_iter().map(Arc::new).collect());
            clip.set_clips(true);
            Arc::new(clip)
        };
        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(PatternDef::new("Clipped", vec![clip(1)]));
        let paint = vectorcraft_doc::pattern::pattern_paint("Clipped");
        d.graphic_styles.push(GraphicStyle::new("Clipped", Appearance::basic(paint, Paint::None, 0.0)));
        let lib = StyleLibrary::from_document(&d, &[], "Mine".into()).unwrap();
        let lib = style_libs::read(&style_libs::write(&lib), "Mine").unwrap();
        assert_eq!(lib.patterns[0].art[0].clipping_path_index(), Some(0), "first in the file");
        let brushes = Brushes::new(&d, &lib, &[]);
        assert_eq!(matching_pattern(&d, &lib, &lib.patterns[0], &brushes).map(|p| p.name.as_str()), Some("Clipped"));
        d.patterns[0].art = vec![clip(0)];
        assert!(matching_pattern(&d, &lib, &lib.patterns[0], &brushes).is_none(), "the other square clips");
    }

    #[test]
    fn library_pattern_matches_the_copied_fitted_path_with_duplicate_ids() {
        use craft_geom::{Affine, shapes};
        use vectorcraft_doc::fitted_text::FittedPath;
        use vectorcraft_doc::{ClippingPathAt, TextKind};

        let path_id = NodeId(1);
        let square = |size| Node::path(path_id, shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
        let mut clipping_path = square(80.0);
        clipping_path.set_clipping_path(true);
        let fitted = FittedPath { path: path_id, contour: 0, distance: 0.0, reversed: false };
        let mut text = TextObject::point(Point::ZERO, "Hi", CharStyle::default());
        text.kind = TextKind::OnPath { path: fitted.type_path(&clipping_path, Affine::IDENTITY).unwrap(), start: 0.25, end: None };
        text.fitted = Some(Box::new(fitted));
        let text = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        let mut clip = Node::group(NodeId(3), vec![Arc::new(clipping_path), Arc::new(square(40.0)), Arc::new(text)]);
        clip.set_clips(true);
        let lib = StyleLibrary { patterns: vec![PatternDef::new("Clipped type", vec![Arc::new(clip.clone())])], ..Default::default() };
        let wanted = &lib.patterns[0];
        let mut d = Document::new(100.0, 100.0);
        let mut same = d.reid(&clip);
        same.put_clipping_paths(ClippingPathAt::Top);
        clip.put_clipping_paths(ClippingPathAt::Top);
        let different = d.reid(&clip);
        for (copy, matches) in [(different, false), (same, true)] {
            d.patterns = vec![PatternDef { art: vec![Arc::new(copy)], ..wanted.clone() }];
            let brushes = Brushes::new(&d, &lib, &[]);
            assert_eq!(matching_pattern(&d, &lib, wanted, &brushes).is_some(), matches);
            assert_eq!(super::same_tile(&d, &lib, &d.patterns[0], wanted, &brushes), matches);
        }
    }

    /// Comparing a document's pattern with a library's holds the art of an opacity mask that the tile's
    /// objects share once, and the mask inside it once, with brush names and the place of a clipping path
    /// that differ. The patterns match whichever of them shares the masks, and not when a mask differs.
    #[test]
    fn comparing_patterns_copies_an_opacity_mask_that_objects_share_once() {
        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default_art());
        let brushed = |id| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            stroke.brush = Some("Nib".into());
            let mut n = square(id);
            n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
            n
        };
        // `apart`: each object has a copy of the mask.
        let tile = |base: u64, clip_first: bool, apart: bool, opacity: f32| {
            let mut inner = brushed(base + 1);
            inner.opacity = opacity;
            let inner = OpacityMask::new(inner, true);
            let mut path = square(base + 2);
            path.set_clipping_path(true);
            let mut members = vec![Arc::new(path)];
            for id in base + 3..base + 5 {
                members.push(Arc::new(square(id).with_mask(Some(Box::new(inner.clone())))));
            }
            if !clip_first {
                members.rotate_left(1);
            }
            let mut clip = Node::group(NodeId(base + 5), members);
            clip.set_clips(true);
            let mask = OpacityMask::new(clip, true);
            let own = || if apart { OpacityMask::new(Node::clone(&mask.art), true) } else { mask.clone() };
            let art = (base + 6..base + 9).map(|id| Arc::new(square(id).with_mask(Some(Box::new(own()))))).collect();
            PatternDef::new("Marks", art)
        };
        let shared = tile(0, false, false, 1.0);
        for clip_first in [false, true] {
            let tile = tile(0, clip_first, false, 1.0);
            assert_eq!(super::comparable_tile(&super::tile_key(&tile.art), None).tree_count(), 5, "three objects and two masks");
        }

        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(shared);
        for (apart, opacity, same) in [(false, 1.0, true), (true, 1.0, true), (false, 0.5, false), (true, 0.5, false)] {
            // The same ids, and other ids with the clipping path in another place.
            for (base, clip_first) in [(0, false), (100, true)] {
                let lib = StyleLibrary { patterns: vec![tile(base, clip_first, apart, opacity)], ..Default::default() };
                let brushes = Brushes::new(&d, &lib, &[]);
                let found = matching_pattern(&d, &lib, &lib.patterns[0], &brushes).is_some();
                let kept = super::same_tile(&d, &lib, &d.patterns[0], &lib.patterns[0], &brushes);
                assert_eq!((found, kept), (same, same), "apart: {apart}, opacity: {opacity}, base: {base}");
            }
        }
    }

    /// Tiles whose masks are nested, with two objects that share the mask at each level, match by all of their
    /// masks, the innermost one too.
    #[test]
    fn tiles_with_nested_shared_opacity_masks_match_by_all_their_masks() {
        const LEVELS: usize = 8;
        let tile = |opacity: f32| {
            let mut inner = Node::group(NodeId(1), vec![]);
            inner.opacity = opacity;
            let mut mask = OpacityMask::new(inner, true);
            let masked = |id: u64, mask: &OpacityMask| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))));
            for _ in 1..LEVELS {
                let members = vec![masked(2, &mask), masked(3, &mask)];
                mask = OpacityMask::new(Node::group(NodeId(4), members), true);
            }
            PatternDef::new("Marks", vec![masked(5, &mask)])
        };
        let mut d = Document::new(100.0, 100.0);
        d.patterns = vec![tile(1.0)];
        let lib = StyleLibrary { patterns: vec![tile(1.0), tile(0.5)], ..Default::default() };
        let brushes = Brushes::new(&d, &lib, &[]);
        assert!(matching_pattern(&d, &lib, &lib.patterns[0], &brushes).is_some());
        assert!(super::same_tile(&d, &lib, &d.patterns[0], &lib.patterns[0], &brushes));
        assert!(!super::same_tile(&d, &lib, &d.patterns[0], &lib.patterns[1], &brushes));
    }

    #[test]
    fn only_the_files_own_unread_style_note_refuses_its_library() {
        assert!(!styles_unread(&[format!("a placed EPS file: {STYLES_UNREAD}")]));
        assert!(styles_unread(&[STYLES_UNREAD.to_string()]));
    }
}
