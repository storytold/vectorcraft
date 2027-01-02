//! Graphic style libraries (Window → Graphic Style Libraries, the Graphic Styles panel's library
//! button): read-only sets of graphic styles the library panel shows. The built-in libraries are
//! generated in [`vectorcraft_doc::style_libs`]; User Defined ones are the `.vcstyles` files in the
//! user library folder ([`Libraries`]), and Other Library… loads more from files.
//! `graphicStyle.addFromLibrary` copies styles into the document; `graphicStyle.saveLibrary`
//! writes the document's.

use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};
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
use super::object::CopyCount;
use super::swatchlib::{
    Commands, FileData, LibraryFile, LibraryInfo, concealed_library_id, concealed_library_ids, has_folder, json_renamed, names_param, shown_id,
    shown_library_id, stem,
};
use super::textwrap::AddedWrap;
use super::tile_fit::{may_fit_here, same_options};
use super::{CommandSpec, Result, Session, always, bad, checked_ids_param, cmd, has_doc, str_param, switch_or, text_param, unique_name};

mod brushes;

use brushes::{Brushes, tile_key};

/// The commands for User Defined graphic style libraries.
const USER: Commands<StyleLibrary> = Commands {
    rename: "graphicStyle.renameLibrary",
    delete: "graphicStyle.deleteLibrary",
    list: "graphicStyle.libraries",
    noun: "graphic style library",
    of: |s| &mut s.style_libraries,
    all: libraries,
    find: library,
};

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
            "{library: id or name, name? | names?: [style names in the library] (default: all of it), apply?: false (also apply the first one to `ids` or the selection, as graphicStyle.apply; with nothing selected or targeted and no ids the next object drawn takes it, see appearance.newArt), add?: false (with apply: add its appearance on top, as Alt-click), ids? (with apply, an empty list is refused, as is a library without styles)} copy library styles into the document's Graphic Styles as one undo step (with the apply). A style the document already has (same name and look, whether or not its colors are linked to swatches) isn't added again. If it names a missing brush the library supplies under that name, the style is reused and the brush is restored in the same undo step. A name taken by another style gets a number (\"Halo 2\"). The patterns and brushes they paint with come along, the brushes their pattern tiles' strokes use included (a name taken by another pattern or swatch, by another brush, or by a missing brush that a document stroke names gets a number, including references in type paths, opacity masks, Shaper edits, graphic styles and the art of unused brushes; otherwise, one the document already has under any name is used as it is) → {library, added: [names in the document], existing: [names already there], applied?: name (applied to objects), newArt?: true (set for the next object drawn), warning?: a brush the styles use is in neither the library nor the document, so their strokes are drawn without it, or the type in a pattern keeps its saved Text Wrap shapes, warningDetails?: the same warnings as separate strings}",
            has_doc,
            add
        ),
        cmd!(
            "graphicStyle.saveLibrary",
            "Save Graphic Style Library…",
            ["Window", "Graphic Styles"],
            None,
            "{path?, names?: [style names] (default: all), name?: library name (default: the document's), user?: false (save into the user library folder, listed under User Defined)} save the document's graphic styles as a .vcstyles library (JSON: the styles, unlinked from swatches, and the patterns and brushes they paint with, the brushes their pattern tiles' strokes use included, with brush art unlinked from swatches and graphic styles and pattern brush tiles detached from their source swatches); refuses to save a style whose pattern tile or brush art holds an object other than a path, compound path or group (an image, type or a gradient mesh, for example), or uses another pattern, or a symbol or image in a 3D effect, Shaper edits included; whose pattern tile uses a swatch, or strokes with a brush the document doesn't have or a placed file's brush; or whose brush art uses another brush → {path, count, library?: id when saved to the user folder}; without path or user → {data: the file's text, count}",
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
        cmd!(
            "graphicStyle.copyLibraryToUser",
            "Copy Graphic Style Library to User Defined",
            ["Window", "Graphic Style Libraries"],
            None,
            "{library: id or name of a loaded library (category \"loaded\", graphicStyle.loadLibrary)} copy it, unless its file changed since it was loaded, into the user library folder of the desktop app, whose libraries VectorCraft lists as User Defined every time it starts → {library: the copy's id, name, copied: false when the folder already has the same file, path?}. A .vcstyles file is copied as it is; the styles of any other document are written to one, which is an error for a style whose pattern art such a file can't keep. No file is replaced. Not an undo step",
            has_user_folder,
            copy_to_user
        ),
        cmd!(
            "graphicStyle.renameLibrary",
            "Rename Graphic Style Library",
            ["Window", "Graphic Style Libraries"],
            None,
            "{library: id or name of a User Defined library, name: its new name (1 to 256 characters, without white space around it; another graphic style library can't have it, compared without case)} rename a library in the user library folder → {library: its id now, name, renamed: false when it has that name already, path?}. The name inside its file changes and nothing else there; the file gets the name too, with `-` for characters a file name can't have, and never replaces another file. Open panels and settings follow. An error, with the libraries listed again, when the file was changed since it was listed. Not an undo step",
            has_user_folder,
            |s, p| USER.rename(s, p)
        ),
        cmd!(
            "graphicStyle.deleteLibrary",
            "Delete Graphic Style Library",
            ["Window", "Graphic Style Libraries"],
            None,
            "{library: id or name of a User Defined library, sha256?: the hexadecimal SHA-256 of the only version of its file to delete} delete a library and its file from the user library folder → {library, name, deleted: false when the file was gone already}. This can't be undone, and runs without asking. Graphic styles already in documents stay. Built-in and loaded libraries can't be deleted. An error, with the libraries listed again, when the file was changed since it was listed",
            has_user_folder,
            |s, p| USER.delete(s, p)
        ),
    ]
}

/// There is a user library folder for graphic style libraries (the desktop app sets one).
fn has_user_folder(s: &Session) -> std::result::Result<(), String> {
    has_folder(&s.style_libraries)
}

fn copy_to_user(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graphicStyle.copyLibraryToUser";
    USER.copy(s, p, C, STYLES_EXT, |lib| {
        check_brushes(lib, C)?;
        check_can_write(lib, C, "Open the document")?;
        Ok(style_libs::write(lib).into_bytes())
    })
}

impl LibraryFile for StyleLibrary {
    const EXTS: &'static [&'static str] = &[STYLES_EXT];
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String> {
        read_library(&String::from_utf8_lossy(bytes), stem)
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn renamed(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
        json_renamed(bytes, name)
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

/// Pattern `name` of `lib` in `d`, with the brushes its tile strokes use brought along and named as
/// in `d` ([`Brushes::bring_tile`]): the document's own when it has the same pattern (under any
/// name), else the library's added (under a free name), its type wrapped with `wrap`. Returns the name
/// it has in `d`. `copied` counts the tiles the command copies: an error when they would copy the opacity
/// masks their objects share into too many objects ([`CopyCount::add_shared`]).
fn bring_pattern(
    d: &mut Document,
    lib: &StyleLibrary,
    name: &str,
    brushes: &mut Brushes,
    wrap: &mut AddedWrap,
    copied: &mut CopyCount,
) -> Result<String> {
    let Some(def) = lib.patterns.iter().find(|p| p.name == name) else { return Ok(name.to_string()) };
    if let Some(same) = matching_pattern(d, def, brushes) {
        let (name, art) = (same.name.clone(), same.art.clone());
        brushes.restore_tile(&art);
        return Ok(name);
    }
    copied.add_shared(&def.art)?;
    let mut def = def.clone();
    brushes.bring_tile(&mut def.art);
    let new = unique_name(name, |n| d.pattern(n).is_some() || d.swatch_name_taken(n));
    let mut art = copy_tile_art(d, &def.art);
    // A library read from a file holds type without its layout.
    art.iter_mut().for_each(|n| super::typecmd::refresh_bounds_in(d, n));
    super::patterncmds::add_pattern(d, PatternDef { name: new.clone(), art, ..def });
    wrap.resolve(d, |d, art| d.patterns.iter_mut().filter(|p| p.name == new).flat_map(|p| p.art.iter_mut()).for_each(art));
    Ok(new)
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
/// A tile whose missing brush the library would restore matches only when no other tile does, as
/// the brush comes back for every stroke that names it. A tile that is another because the document
/// fitted it to its art ([`may_fit_here`]) matches only when no tile with the same rectangle does.
fn matching_pattern<'a>(d: &'a Document, def: &PatternDef, brushes: &Brushes) -> Option<&'a PatternDef> {
    matching_among(d, def, brushes, false).or_else(|| matching_among(d, def, brushes, true))
}

/// [`matching_pattern`] among the patterns of `d` with the rectangle of `def`, or with `fitted` among those whose
/// tile is another because `d` fitted it to its art. Measuring the art of a tile copies the document, so only a
/// tile with the same art is measured.
fn matching_among<'a>(d: &'a Document, def: &PatternDef, brushes: &Brushes, fitted: bool) -> Option<&'a PatternDef> {
    let same = |p: &PatternDef| if fitted { may_fit_here(d, p, def) } else { same_options(p, def) };
    let fits = |p: &PatternDef| !fitted || tile_fits_art(d, p);
    let wanted_key = tile_key(&def.art);
    let wanted_art = LazyCell::new(|| comparable_tile(&wanted_key, None));
    let (lacking, whole): (Vec<&PatternDef>, Vec<&PatternDef>) = d
        .patterns
        .iter()
        .filter(|p| p.art.len() == def.art.len() && same(p))
        .filter(|p| brushes.match_tile_names(&p.art, &def.art))
        .partition(|p| brushes.restores_tile(&p.art));
    [whole, lacking].into_iter().find_map(|tiles| {
        let exact = tiles.iter().find(|p| same_art_exactly(&tile_key(&p.art), &wanted_key) && fits(p));
        exact
            .or_else(|| tiles.iter().find(|p| comparable_tile(&tile_key(&p.art), Some(d)).same(&wanted_art) && fits(p)))
            .or_else(|| tiles.iter().find(|p| same_wrapped_now(&tile_key(&p.art), &wanted_key, |a, b| same_tile_art(d, a, b)) && fits(p)))
            .copied()
    })
}

/// Does the document's tile `p` match library tile `def`, as [`matching_pattern`] compares them?
fn same_tile(d: &Document, p: &PatternDef, def: &PatternDef, brushes: &Brushes) -> bool {
    let same = same_options(p, def);
    if p.art.len() != def.art.len() || !(same || may_fit_here(d, p, def)) || !brushes.match_tile_names(&p.art, &def.art) {
        return false;
    }
    let (have, wanted) = (tile_key(&p.art), tile_key(&def.art));
    let same_art =
        same_art_exactly(&have, &wanted) || same_tile_art(d, &have, &wanted) || same_wrapped_now(&have, &wanted, |a, b| same_tile_art(d, a, b));
    same_art && (same || tile_fits_art(d, p))
}

/// Library style `g` as a document style: its patterns brought along (`renamed`: library pattern
/// name → its name in `d`, filled in as they come), the `brushes` its strokes and pattern tiles use
/// too, and a free name and id. `wrap`, `copied` and the error are as in [`bring_pattern`].
fn adopt(
    d: &mut Document,
    lib: &StyleLibrary,
    g: &GraphicStyle,
    renamed: &mut HashMap<String, String>,
    brushes: &mut Brushes,
    wrap: &mut AddedWrap,
    copied: &mut CopyCount,
) -> Result<GraphicStyle> {
    let mut g = g.clone();
    for it in &mut g.appearance.items {
        if let Paint::Pattern { pattern, .. } = it.paint_mut() {
            let new = match renamed.get(pattern.as_str()) {
                Some(new) => new.clone(),
                None => bring_pattern(d, lib, pattern, brushes, wrap, copied)?,
            };
            renamed.insert(std::mem::replace(pattern, new.clone()), new);
        }
    }
    brushes.bring(&mut g);
    g.name = unique_name(&g.name, |n| d.graphic_style(n).is_some());
    g.id = d.next_graphic_style_id();
    Ok(g)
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
/// An error when the patterns added would copy the opacity masks that objects of their tiles share into
/// too many objects ([`bring_pattern`]).
fn add_plain(s: &mut Session, lib: &StyleLibrary, picked: &[&GraphicStyle]) -> Result<(PlacedStyles, bool, Option<&'static str>)> {
    let d = &s.doc()?.doc;
    let mut brushes = Brushes::new(d, lib);
    let (existing, mut renamed) = loop {
        let previous = brushes.count();
        let existing: Vec<_> = picked.iter().map(|g| reusable_plain_style(d, lib, &brushes, g)).collect();
        // Restore the names reused styles already reference before assigning brushes to new styles.
        for (style, name) in picked.iter().zip(&existing) {
            let Some(have) = name.as_deref().and_then(|name| d.graphic_style(name)) else { continue };
            brushes.restore(have);
            for (pattern, kept) in style.patterns().zip(have.patterns()) {
                if lib.patterns.iter().any(|p| p.name == pattern)
                    && let Some(tile) = d.pattern(kept)
                {
                    brushes.restore_tile(&tile.art);
                }
            }
        }
        // Restore brushes in matching tiles and record the tiles for adoption.
        let mut renamed = HashMap::new();
        for (style, name) in picked.iter().zip(&existing) {
            if name.is_some() {
                continue;
            }
            for pattern in style.patterns() {
                if !renamed.contains_key(pattern)
                    && let Some(def) = lib.patterns.iter().find(|p| p.name == pattern)
                    && let Some(tile) = matching_pattern(d, def, &brushes)
                {
                    brushes.restore_tile(&tile.art);
                    renamed.insert(pattern.to_string(), tile.name.clone());
                }
            }
        }
        if brushes.count() == previous {
            break (existing, renamed);
        }
    };
    if existing.iter().all(Option::is_some) && !brushes.has_additions() {
        return Ok((existing.into_iter().flatten().map(|name| (name, false)).collect(), false, None));
    }
    s.edit("Add to Graphic Styles", |d, _| {
        let (mut wrap, mut copied) = (AddedWrap::new(), CopyCount::default());
        let placed = picked
            .iter()
            .zip(existing)
            .map(|(g, existing)| {
                if let Some(name) = existing {
                    return Ok((name, false));
                }
                let new = adopt(d, lib, g, &mut renamed, &mut brushes, &mut wrap, &mut copied)?;
                let name = new.name.clone();
                d.graphic_styles.push(new);
                Ok((name, true))
            })
            .collect::<Result<PlacedStyles>>()?;
        brushes.store(d);
        Ok((placed, true, wrap.note()))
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
        let Some(def) = lib.patterns.iter().find(|tile| tile.name == *pattern) else { continue };
        let Paint::Pattern { pattern: kept, .. } = have_item.paint() else { return false };
        if !d.pattern(kept).is_some_and(|p| same_tile(d, p, def, brushes)) {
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
    check_can_write(&lib, C, "Save the drawing")?;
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

/// An error of command `cmd` when a style of `lib`, the styles of a document, draws with a brush that
/// `lib` doesn't hold.
fn check_brushes(lib: &StyleLibrary, cmd: &str) -> Result<()> {
    let held: HashSet<&str> = lib.brushes.iter().filter_map(|b| b.get("name").and_then(Value::as_str)).collect();
    for style in &lib.styles {
        if let Some(brush) = style.brushes_with_tiles(&lib.patterns).into_iter().find(|brush| !held.contains(brush)) {
            return Err(bad(
                cmd,
                format!("graphic style `{}` uses brush `{brush}`, which the library cannot keep. Open the document to keep the brush.", style.name),
            ));
        }
    }
    Ok(())
}

/// An error of command `cmd` when a `.vcstyles` file can't keep all the pattern art of `lib`. `keep` is
/// what the error says to do to keep that art ("Save the drawing").
fn check_can_write(lib: &StyleLibrary, cmd: &str, keep: &str) -> Result<()> {
    // The library has the tile art, but its file bytes live elsewhere in the document.
    if let Some(tile) = lib.patterns.iter().find(|tile| pattern_tile_uses_files(tile))
        && let Some(style) = lib.styles.iter().find(|style| style.patterns().any(|pattern| pattern == tile.name))
    {
        return Err(bad(
            cmd,
            format!(
                "Graphic style `{}` uses pattern tile `{}`, which contains an image or placed document. {keep} to keep the tile's artwork.",
                style.name, tile.name
            ),
        ));
    }
    let recovery = format!("{keep} to keep the tile artwork.");
    check_tile_brushes(lib, cmd, &recovery)?;
    check_library_tiles(lib, cmd, &recovery)
}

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
        let brushes = Brushes::new(&d, &lib);
        assert_eq!(matching_pattern(&d, &lib.patterns[0], &brushes).map(|p| p.name.as_str()), Some("Measured"));
        assert!(matches_plain_style(&d, &lib, &brushes, &have, &wanted));

        lib.patterns[0].art = vec![text(30, "Bye", false)];
        let brushes = Brushes::new(&d, &lib);
        assert!(matching_pattern(&d, &lib.patterns[0], &brushes).is_none());
        assert!(!matches_plain_style(&d, &lib, &brushes, &have, &wanted));
    }

    /// A style is not added when its pattern would copy an opacity mask that the tile's objects share into
    /// too many objects. A smaller tile is added, with a mask of its own for each object.
    #[test]
    fn a_style_whose_pattern_shares_a_large_opacity_mask_is_not_added() {
        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        let group = Node::group(NodeId(1), (2..1001).map(|id| Arc::new(square(id))).collect());
        let mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
        let tile = (1001..1253).map(|id| Arc::new(square(id).with_mask(mask.clone()))).collect();
        let mut appearance = Appearance::default();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Marks"));
        let mut lib = StyleLibrary {
            styles: vec![GraphicStyle::new("Marked", appearance)],
            patterns: vec![PatternDef::new("Marks", tile)],
            ..Default::default()
        };
        let mut s = crate::Session::new();
        s.execute("file.new", &serde_json::json!({"width": 200, "height": 100})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();

        let error = super::add_plain(&mut s, &lib, &[&lib.styles[0]]).unwrap_err().to_string();
        assert!(error.contains("would hold too many objects (at most 250000)"), "{error}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);

        // The first pattern is within the limit, and the two together are over it.
        let rest = lib.patterns[0].art.split_off(200);
        lib.patterns.push(PatternDef::new("Rest", rest));
        let mut appearance = Appearance::default();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Rest"));
        lib.styles.push(GraphicStyle::new("Second", appearance));
        super::add_plain(&mut s, &lib, &[&lib.styles[0], &lib.styles[1]]).unwrap_err();
        assert_eq!(s.doc().unwrap().doc, before);

        lib.patterns[0].art.truncate(3);
        super::add_plain(&mut s, &lib, &[&lib.styles[0]]).unwrap();
        let art = &s.doc().unwrap().doc.pattern("Marks").unwrap().art;
        assert_eq!((art.len(), crate::cmd::object::shared_mask_objects(art.iter().map(|n| &**n))), (3, 0));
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
        let brushes = Brushes::new(&d, &lib);
        assert_eq!(matching_pattern(&d, &lib.patterns[0], &brushes).map(|p| p.name.as_str()), Some("Clipped"));
        d.patterns[0].art = vec![clip(0)];
        assert!(matching_pattern(&d, &lib.patterns[0], &brushes).is_none(), "the other square clips");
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
            let brushes = Brushes::new(&d, &lib);
            assert_eq!(matching_pattern(&d, wanted, &brushes).is_some(), matches);
            assert_eq!(super::same_tile(&d, &d.patterns[0], wanted, &brushes), matches);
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
                let brushes = Brushes::new(&d, &lib);
                let found = matching_pattern(&d, &lib.patterns[0], &brushes).is_some();
                let kept = super::same_tile(&d, &d.patterns[0], &lib.patterns[0], &brushes);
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
        let brushes = Brushes::new(&d, &lib);
        assert!(matching_pattern(&d, &lib.patterns[0], &brushes).is_some());
        assert!(super::same_tile(&d, &d.patterns[0], &lib.patterns[0], &brushes));
        assert!(!super::same_tile(&d, &d.patterns[0], &lib.patterns[1], &brushes));
    }

    #[test]
    fn only_the_files_own_unread_style_note_refuses_its_library() {
        assert!(!styles_unread(&[format!("a placed EPS file: {STYLES_UNREAD}")]));
        assert!(styles_unread(&[STYLES_UNREAD.to_string()]));
    }
}
