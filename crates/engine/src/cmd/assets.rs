//! Window → Asset Export and Object → Collect for Export: art collected as assets
//! ([`vectorcraft_doc::ExportAsset`]), exported each on its own, cropped to its art, at the export
//! settings Export for Screens shares (`document.exportSettings`). File → Export Selection collects
//! the selection this way and opens Export for Screens on its Assets tab (a UI command).

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_doc::{Document, ExportAsset, NodeId, cancel};
use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};
use vectorcraft_render::effects::{SolidMesh, exports_three_d};

use super::edit::{refuse_symbol_part, roots_in_paint_order, selected_roots};
use super::fileio::{
    DEFAULT_FORMAT_3D, FORMATS_3D, LibrarySurfaces, OutputCrops, SCREEN_SETTINGS_KEYS, TEXTURE_SIZE, TEXTURE_SIZES, Texture, TextureBudget,
    TextureReads, check_files_not_lossy_overwrite, check_replaceable, check_screen_settings, create_dir, export_screens, first_screen_folders,
    image_maps, lossy_source, may_match_larger, mesh_file_names, mesh_files_in, readable_screen_settings, replaced, replaces_reply, safe_file_name,
    screen_file_names_of, store_screen_settings, textures, with_screen_export_preset,
};
use super::{
    CommandSpec, EngineError, Result, Session, bad, checked_ids_param, cmd, has_doc, ok, recorded_switch_or, str_param, switch_or, text_param,
};

/// The longest asset name kept (characters).
const MAX_NAME: usize = 255;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "assets.add",
            "Collect for Export",
            ["Object", "Collect for Export"],
            None,
            "{ids?: [id…] (default: the selected objects; a layer id collects the art under it, including in its sublayers), multiple?: true (an asset per object, where an object inside another collected object is part of that object's asset and a path of a compound path stands for the compound path; false: one asset of them all), name?: (the asset's name, when it makes one)} collect art as assets for Window › Asset Export and Export for Screens' Assets tab, named after the object (else Asset 1, Asset 2…); art already collected as such an asset keeps it → {assets: [asset id…] (in order), added: n}. Assets follow their art: moving it moves the crop, deleting it removes it from the asset",
            has_doc,
            add
        ),
        cmd!(
            "assets.remove",
            "Remove Asset",
            [],
            None,
            "{assets: [asset id…]} take assets out of the Asset Export panel (their art stays) → {removed: n}",
            has_doc,
            remove
        ),
        cmd!("assets.rename", "Rename Asset", [], None, "{asset: id, name} rename an asset (its files' names)", has_doc, rename),
        cmd!(
            query "assets.list",
            "Assets",
            [],
            None,
            "{} → {assets: [{id, name, nodes: [id…], bounds: [x, y, width, height] | null (the crop: the bounds the renderer measures for what its art draws, effects included, with the clips of the groups and layers that hold it), format3D: usda|usdz|gltf|obj | null (a 3D asset's mesh format; null for art exported as pictures)}]} the Asset Export panel's assets, in order",
            has_doc,
            list
        ),
        cmd!(
            "assets.export",
            "Export Assets",
            [],
            None,
            "{assets?: [asset id…] (default all but the 3D assets, which assets.export3D writes), folder?, zip?, openLocation?, formats?, preset?, settings?, prefix?, subfolders?, folders? (as document.exportForScreens takes it), antiAlias?, richBlack?: bool (as document.exportForScreens takes it), artboardSize?: bool (Use Artboard Size: each file has the size of the artboard its art is on, as document.exportForScreens takes it), acknowledgeLoss?: bool (as document.exportForScreens takes it)} each asset's art alone, cropped to it (or, with artboardSize, at the size of its artboard), in every format row: document.exportForScreens {assets} at the document's export settings (document.exportSettings) under the ones given; with subfolders false and no folders given every file goes into the folder itself, mobile and density rows too (a saved subfolders false keeps a saved folder per format or item) → what document.exportForScreens returns (no folder: the files, or one zip, as dataBase64; warnings name a key in the rows or settings given that only another format takes, not one in the remembered settings). Leaves the remembered settings as they are (assets.settings.set changes them)",
            has_doc,
            export
        ),
        cmd!(
            "assets.add3D",
            "Export 3D Object",
            [],
            None,
            "{ids?: [id…] (default: the selected objects), format?: usda|usdz|gltf|obj (default usda, or gltf for an object using a library surface)} collect each object with an Extrude & Bevel, Revolve, Inflate or Rotate effect as a 3D asset of Window › Asset Export, named after the object (else Asset 1, Asset 2…): assets.export3D writes it as a mesh file. An object already collected as a 3D asset keeps it; an object in ids without such an effect is refused. Without ids, the selected objects without one (on a group or layer, one on its fill or stroke draws nothing and does not count), and a selected object inside another selected object that has one, are left out. Also without ids, a selected member of a compound shape with a 3D effect that can be exported stands for the compound shape, unless the member is targeted by its circle in the Layers panel. A selected path inside a compound path stands for the compound path. An id in ids is taken as given, including the id of a path inside a compound path. Refused when none is left → {assets: [asset id…] (in order), added: n}",
            has_doc,
            add_3d
        ),
        cmd!(
            "assets.set3DFormat",
            "3D Export Format",
            [],
            None,
            "{assets: [asset id…], format: usda|usdz|gltf|obj} the mesh format 3D assets export to (Asset Export's Format for a 3D asset) → {changed: n}",
            has_doc,
            set_3d_format
        ),
        cmd!(
            "assets.export3D",
            "Export 3D Assets",
            [],
            None,
            "{assets?: [asset id…] (default every 3D asset), folder?, zip?, textureSize?: 128…4096 (default 1024: the pixels along the longer side of each texture), acknowledgeLoss?: bool (write over the file the document was read from although reading it left things out; without it nothing is written)} each 3D asset's object as a mesh file in its format (assets.set3DFormat), named after the asset: USDA or USDZ, glTF 2.0 (one .gltf, its buffer embedded) or OBJ with its .mtl (whitespace and # in an OBJ's name become _). Every solid of the object (the fill's, each stroke's, a group's members') is a mesh with a material in the color it is painted; faces turned away from the viewer are included, at the object's 3D rotation, y up, about the point it turns about, in points (glTF: meters). A solid painted with a gradient or pattern has a PNG texture of that paint as it lies on the art before the 3D effect, flat and unlit, and every face shows the point of the art it is made from; a gradient follows a Transform, Free Distort or Warp effect before the 3D effect, and a pattern a Transform with Transform Patterns, each copy of the Transform with its own; a contour gradient and a gradient along or across a stroke follow the outline that the effects before the 3D effect leave, and on art that a clipping path cuts the outline of the whole art; one of these on art that an effect other than a move, a turn or an even scale reshapes after a clipping path cuts it, a contour gradient on the characters of stretched or sheared type or with an outline too complex to draw, a gradient that follows an outline past 262144 straight lines in one export (each texture of such a gradient counts as 64 more, and each subpath as another 64 and one for each point of the stroke's width profile), a freeform gradient on copies that are one solid, on art that any effect reshapes after a clipping path cuts it, on type in perspective with a 3D effect of its own, on the characters of stretched or sheared type, on type that an effect reshapes when its type path is painted, or on characters of type in several styles when an effect reshapes the type or the type is in perspective in a group, a gradient (and a pattern under Transform Patterns) on the copies of a Transform that makes more than 64 shapes, or for Extrude & Bevel and Inflate more faces than one object takes, takes the group past 4096 shapes, comes before a 3D (Classic) effect, or is on the object or on the fill or stroke when the 3D effect is on a fill or stroke, and the paint under a library surface without a base color of its own are the average of the gradient's stops or, for a pattern, gray. The graphics mapped onto a plane or onto Extrude & Bevel's front or back cap (threeD.mapGraphic) are a PNG texture of that face: its paint with the graphics drawn over it, flat and unlit, on a mesh of the face's own with texture coordinates; glTF embeds it, USDZ stores it after the layer, and OBJ and USDA write it beside them as <name>-texture-1.png… (whitespace, # and @ become _); a face that is not opaque keeps its opacity in the texture's alpha, and an OBJ also gets <name>-texture-1-opacity.png…, the alpha as gray levels for its map_d. Graphics on Revolve's side (in a group, the side of the member with the longest profile) are a texture of the side unrolled as the canvas lays it out, on a mesh of the side's triangles; its end caps and cut sides stay plain. Graphics on Extrude & Bevel's side are a texture of its walls and bevels unrolled as the canvas lays them out, on a mesh of their triangles that shows them from both sides (in OBJ, which has no such setting, only in an app that draws both sides of a face), once, around the longest contour that is not a hole of the solid with the longest outline; the walls of its holes and the other solids stay plain. A gradient or pattern lies under a side's graphics or mapped art as it does without them. The Map Art of Extrude & Bevel (Classic) and Revolve (Classic) (threeD.mapArt) is a texture of each mapped surface laid out flat, the face's paint under the symbol, on a mesh of the surface's own (in glTF, a primitive of the object's one mesh): the opacity of the fill or stroke applies to both together, Shade Artwork is left out with the rest of the lighting, and with Invisible Geometry only the mapped surfaces are written, clear around the art (an object is refused when no map has art that overlaps its surface; art in a hole of a cap, or that draws nothing, does not). Library surfaces keep their PBR maps and UV transforms in every format, the pictures embedded, stored or beside the file as above, each with a -texture-N number of its own (an OBJ's opacity pictures too), at most 128 MiB for one asset, and outside glTF 536,870,912 pixels (a picture that materials share counts once), 2,147,483,648 drawn for them, and 128 MiB of maps prepared for them; what a format has no place for is drawn into a picture or left out, graphics mapped onto such a surface are left out, and warnings names some of those changes, not all; outside glTF, maps with no effect on the surface (all but base color and opacity on an unlit one, emissive when its color is black) are left out without a warning; a gradient or pattern that is averaged or gray as above gives a warning, except under a library surface. Files that would share a name get -2, -3…; an object with a hole that crosses its face's outline or another hole, or with more than 2,000,000 triangles, or as glTF with a library surface of alpha mode Mask on art that is not opaque, or graphics that take the textures of one export past 67,108,864 pixels or 128 MiB (their opacity pictures count toward the bytes only), is refused; gradients and patterns, but not those under the graphics of a flat face, which count as graphics do, take at most half of each (the whole texture of a side with one under its graphics or mapped art counts toward that half of the bytes), and laying them out under the graphics or mapped art of sides at most 67,108,864 steps in one export, and past that, or when the rest of the export would otherwise be refused, they are written in one color with a warning → {files: [path…], warnings?: [text…]} (no folder: {files: [{name, dataBase64}]}, or with zip one zip as {name, dataBase64, files})",
            has_doc,
            export_3d
        ),
        cmd!(
            "assets.settings.set",
            "Asset Export Settings",
            [],
            None,
            "{exportPreset?: (a preset of document.exportPresets.list: its formats or preset, its format settings over the saved ones, its prefix (none when it has none), its folders (or subfolders: rows or none) with subfolders on for rows, antiAlias, and artboardSize; the other keys go over it), formats?, preset?: mobile|density|\"\" (none), settings?, prefix?, subfolders?: true|false (Create Sub-folders: true sorts the files into a folder per row; false puts assets.export's files in the folder itself and, given without exportPreset, sets a remembered folder per format or item to none as well), antiAlias?, artboardSize?: true|false (Use Artboard Size: the files of assets have the size of the artboard their art is on, as document.exportForScreens takes it; false by default), openLocation?: true|false (Open Location after Export: remembered in document.exportSettings, not in presets or the reply; given only artboardSize, openLocation or both, a document without settings keeps Create Sub-folders as the last export left it, else on)} change the export settings the Asset Export panel and Export for Screens share (document.exportSettings; the values of document.exportForScreens; null removes one): formats replace a preset, a preset replaces the formats → {settings}. Not an undo step",
            has_doc,
            settings_set
        ),
    ]
}

/// `e` as an error of command `cmd` (for errors of the export underneath).
pub(crate) fn of_cmd(cmd: &str, e: EngineError) -> EngineError {
    match e {
        EngineError::BadParams { msg, .. } => bad(cmd, msg),
        e => e,
    }
}

/// `name` trimmed and at most [`MAX_NAME`] characters long (`None` when empty).
fn clean_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().take(MAX_NAME).collect();
    (!n.is_empty()).then_some(n)
}

/// Ids of art under `id`: the id itself when it is not a layer, else every non-layer under it
/// (sublayers unfolded). Layers alone have nothing to collect.
fn art_under(doc: &vectorcraft_doc::Document, id: NodeId, out: &mut Vec<NodeId>) {
    let _ = visit_art(doc, id, &mut |art| {
        out.push(art);
        ControlFlow::Continue(())
    });
}

/// Whether `assets.add {ids: [id]}` finds art to collect under `id` ([`art_under`]): any object but a ruler guide, or
/// a layer holding one in it or in one of its sublayers. It stops at the first one.
pub fn collects_art(doc: &vectorcraft_doc::Document, id: NodeId) -> bool {
    visit_art(doc, id, &mut |_| ControlFlow::Break(())).is_break()
}

/// Calls `f` with each id [`art_under`] lists, in its order, until `f` breaks.
fn visit_art(doc: &vectorcraft_doc::Document, id: NodeId, f: &mut impl FnMut(NodeId) -> ControlFlow<()>) -> ControlFlow<()> {
    let Some(n) = doc.node(id) else { return ControlFlow::Continue(()) };
    if n.is_layer() {
        for c in n.children().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
            visit_art(doc, c.id, f)?;
        }
        return ControlFlow::Continue(());
    }
    if n.is_ruler_guide() { ControlFlow::Continue(()) } else { f(id) }
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.add";
    let ids = if p.get("ids").is_some_and(|v| !v.is_null()) {
        // An explicit list is authoritative: never silently drop malformed or stale ids.
        let ids = checked_ids_param(s, p, "ids", C)?;
        let d = &s.doc()?.doc;
        let mut art = Vec::new();
        for id in &ids {
            art_under(d, *id, &mut art);
        }
        roots_in_paint_order(d, &art)
    } else {
        selected_roots(s)?
    };
    if ids.is_empty() {
        return Err(bad(C, "select the art to collect (or give its ids)"));
    }
    let name = super::recorded_text(p, "name", C)?.and_then(clean_name);
    let multiple = recorded_switch_or(p, "multiple", true, C)?;
    // A smart connector's label is in the asset of its connector.
    let d = &s.doc()?.doc;
    let sets: Vec<Vec<NodeId>> = if multiple {
        let sets: Vec<Vec<NodeId>> = ids.iter().map(|id| super::connector::with_labels_read(d, &[*id])).collect();
        let taken: HashSet<NodeId> = sets.iter().zip(&ids).flat_map(|(set, id)| set.iter().copied().filter(move |held| held != id)).collect();
        sets.into_iter().zip(&ids).filter(|(_, id)| !taken.contains(id)).map(|(set, _)| set).collect()
    } else {
        vec![super::connector::with_labels_read(d, &ids)]
    };
    if name.is_some() && sets.len() > 1 {
        return Err(bad(C, "a name names one asset: give multiple: false, or one object"));
    }
    // A 3D asset of the same art is another asset.
    let d = &s.doc()?.doc;
    let wanted: HashSet<&[NodeId]> = sets.iter().map(Vec::as_slice).collect();
    let mut existing = HashMap::new();
    for a in &d.assets {
        if a.format_3d.is_none() && wanted.contains(a.nodes.as_slice()) {
            existing.entry(a.nodes.clone()).or_insert(a.id);
        }
    }
    // Nothing new: no undo step.
    if sets.iter().all(|set| existing.contains_key(set)) {
        return Ok(json!({ "assets": sets.iter().filter_map(|set| existing.get(set)).collect::<Vec<_>>(), "added": 0 }));
    }
    s.edit("Collect for Export", |d, _| {
        let (mut out, mut added) = (vec![], 0);
        for nodes in sets {
            if let Some(&id) = existing.get(&nodes) {
                out.push(id);
                continue;
            }
            let own = match nodes.as_slice() {
                [one] => d.node(*one).and_then(|n| n.name.as_deref()).and_then(clean_name),
                _ => None,
            };
            let name = name.clone().or(own).unwrap_or_else(|| d.next_asset_name());
            let id = d.alloc_id().0;
            existing.insert(nodes.clone(), id);
            d.assets.push(ExportAsset { id, name, nodes, format_3d: None });
            out.push(id);
            added += 1;
        }
        Ok(json!({ "assets": out, "added": added }))
    })
}

/// The format of param `format` of command `cmd` ([`FORMATS_3D`]), `default` when it is not given.
fn format_3d_param(p: &Value, cmd: &str, default: Option<&str>) -> Result<String> {
    match (p.get("format"), default) {
        (None, Some(d)) => Ok(d.to_string()),
        (Some(Value::String(f)), _) if FORMATS_3D.contains(&f.as_str()) => Ok(f.clone()),
        _ => {
            let key = "format";
            Err(bad(cmd, format!("`{key}` must be one of {}", FORMATS_3D.join(", "))))
        }
    }
}

/// The asset ids of param `key` of command `cmd`, each a 3D asset of `d`.
fn three_d_asset_ids(d: &vectorcraft_doc::Document, p: &Value, key: &str, cmd: &str) -> Result<Vec<u64>> {
    let ids = asset_ids(p, key, cmd)?;
    for id in &ids {
        match d.asset(*id) {
            None => return Err(bad(cmd, "no such assets (see assets.list)")),
            Some(a) if a.format_3d.is_none() => return Err(bad(cmd, format!("asset {id} isn't a 3D asset"))),
            _ => {}
        }
    }
    Ok(ids)
}

/// The selected objects `assets.add3D` collects without `ids`: those with a 3D effect it exports
/// ([`vectorcraft_render::effects::exports_three_d`]; a member of a compound path or
/// compound shape can count as the compound: [`crate::DocState::three_d_subject`]), layers included, in tree order, dropping
/// each one inside another of them (that one's asset holds it). Refused while an object of a
/// dynamic symbol instance's art is selected, as [`selected_roots`] is.
fn selected_3d_roots(s: &Session) -> Result<Vec<NodeId>> {
    refuse_symbol_part(s)?;
    let st = s.doc()?;
    let found = st.selection.objects.iter().filter_map(|id| st.three_d_subject(*id)).filter(|n| exports_three_d(n)).map(|n| n.id);
    let mut paths: Vec<(Vec<usize>, NodeId)> = st.doc.index_paths(found).into_iter().map(|(id, path)| (path, id)).collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    let mut kept: Vec<(Vec<usize>, NodeId)> = Vec::with_capacity(paths.len());
    for (path, id) in paths {
        if !kept.last().is_some_and(|(outer, _)| path.starts_with(outer)) {
            kept.push((path, id));
        }
    }
    Ok(kept.into_iter().map(|(_, id)| id).collect())
}

fn add_3d(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.add3D";
    let format = format_3d_param(p, C, Some(DEFAULT_FORMAT_3D))?;
    let ids = if p.get("ids").is_some_and(|v| !v.is_null()) { checked_ids_param(s, p, "ids", C)? } else { selected_3d_roots(s)? };
    if ids.is_empty() {
        return Err(bad(C, "select an object with a 3D effect (or give its ids)"));
    }
    let d = &s.doc()?.doc;
    let mut ids = d.paint_order(ids);
    ids.dedup();
    let mut textured = HashSet::new();
    let within = vectorcraft_render::effects::three_d_document(d, ids.iter().filter_map(|id| d.node(*id)));
    for id in &ids {
        let n = d.node(*id).ok_or_else(|| bad(C, format!("no such object {0}", id.0)))?;
        let parts = vectorcraft_render::effects::three_d_meshes_in(Some(&within), n).map_err(|e| {
            let what = n.name.clone().unwrap_or_else(|| format!("#{}", id.0));
            bad(C, format!("{what} can't be exported in 3D: {e}"))
        })?;
        if parts.iter().any(|part| part.surface.is_some()) {
            textured.insert(*id);
        }
    }
    let wanted: HashSet<NodeId> = ids.iter().copied().collect();
    let mut existing = HashMap::new();
    for a in &d.assets {
        if let [node] = a.nodes.as_slice()
            && a.format_3d.is_some()
            && wanted.contains(node)
        {
            existing.entry(*node).or_insert(a.id);
        }
    }
    // Nothing new: no undo step.
    if ids.iter().all(|id| existing.contains_key(id)) {
        return Ok(json!({ "assets": ids.iter().filter_map(|id| existing.get(id)).collect::<Vec<_>>(), "added": 0 }));
    }
    s.edit("Export 3D Object", |d, _| {
        let (mut out, mut added) = (vec![], 0);
        for node in ids {
            if let Some(&id) = existing.get(&node) {
                out.push(id);
                continue;
            }
            let name = d.node(node).and_then(|n| n.name.as_deref()).and_then(clean_name).unwrap_or_else(|| d.next_asset_name());
            let id = d.alloc_id().0;
            let format = if p.get("format").is_none() && textured.contains(&node) { "gltf".into() } else { format.clone() };
            existing.insert(node, id);
            d.assets.push(ExportAsset { id, name, nodes: vec![node], format_3d: Some(format) });
            out.push(id);
            added += 1;
        }
        Ok(json!({ "assets": out, "added": added }))
    })
}

fn set_3d_format(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.set3DFormat";
    let d = &s.doc()?.doc;
    let ids = three_d_asset_ids(d, p, "assets", C)?;
    let format = format_3d_param(p, C, None)?;
    let changed = d.assets.iter().filter(|a| ids.contains(&a.id) && a.format_3d.as_deref() != Some(format.as_str())).count();
    // Nothing changes: no undo step.
    if changed == 0 {
        return Ok(json!({ "changed": 0 }));
    }
    s.edit("3D Export Format", |d, _| {
        for a in d.assets.iter_mut().filter(|a| ids.contains(&a.id)) {
            a.format_3d = Some(format.clone());
        }
        Ok(json!({ "changed": changed }))
    })
}

/// How many files `assets.export3D` writes for 3D asset `a` of `d` alone at the default `textureSize`. The mesh is built,
/// its textures drawn and its library materials' maps prepared only when the format keeps them in files of their own; the
/// answer is then the export's error when that fails. The export's limit on the bytes of its textures is not foreseen.
pub fn mesh_file_count(d: &Document, a: &ExportAsset) -> std::result::Result<usize, String> {
    let format = a.format_3d.as_deref().unwrap_or(DEFAULT_FORMAT_3D);
    let mut images = vec![];
    if matches!(format, "obj" | "usda") {
        let parts = vectorcraft_render::effects::three_d_meshes_to_export(d, a.nodes.iter().filter_map(|id| d.node(*id)))?.0;
        let count = |budget: &mut TextureBudget| {
            let pictures = counted_textures(d, format, &parts, budget)?;
            let library = LibrarySurfaces::new(d, format, &parts, &pictures)?;
            Ok::<_, String>(library.map_or_else(|| image_maps(&pictures), |library| library.image_maps()))
        };
        images = TextureBudget::export(count)?.0;
    }
    Ok(mesh_file_names(&a.name, format, &images)?.len())
}

/// The textures of `parts` in `format`, for [`mesh_file_count`]. They are drawn at the smallest `textureSize`, counted in
/// `budget` at the default one, and those whose files the size can change are drawn again at the default one: textures of
/// about the same shape, which can be the same picture (one file) at one size alone, and an OBJ's textures that can be
/// translucent, which can need an opacity map at one size alone. With a gradient or pattern under a side's graphics, they
/// are all drawn at the default size: whether each side has room for its own depends on what the sides before it take.
fn counted_textures(
    d: &Document,
    format: &str,
    parts: &[SolidMesh],
    budget: &mut TextureBudget,
) -> std::result::Result<Vec<Option<Texture>>, String> {
    let laid_out = |part: &SolidMesh| part.surface.is_none() && part.paint.is_some() && part.graphics.as_ref().is_some_and(|g| g.unrolled);
    if parts.iter().any(laid_out) {
        return textures(d, parts, TEXTURE_SIZE, budget, &mut TextureReads::default());
    }
    budget.counted_size = Some(TEXTURE_SIZE);
    let mut pictures = textures(d, parts, TEXTURE_SIZES.0, budget, &mut TextureReads::default())?;
    let may_match = may_match_larger(&pictures);
    // A texture over an opaque color is opaque at every size.
    let may_be_clear = |part: &SolidMesh| part.color[3] < 1.0 || part.paint.is_some();
    let (again, slots): (Vec<&SolidMesh>, Vec<&mut Option<Texture>>) = parts
        .iter()
        .zip(&mut pictures)
        .zip(may_match)
        .filter(|((part, picture), may_match)| picture.is_some() && (*may_match || format == "obj" && may_be_clear(part)))
        .map(|(drawn, _)| drawn)
        .unzip();
    let drawn = textures(d, again, TEXTURE_SIZE, &mut TextureBudget::default(), &mut TextureReads::default())?;
    for (slot, picture) in slots.into_iter().zip(drawn) {
        *slot = picture;
    }
    Ok(pictures)
}

fn export_3d(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.export3D";
    let d = &s.doc()?.doc;
    let ids = if p.get("assets").is_some_and(|v| !v.is_null()) {
        three_d_asset_ids(d, p, "assets", C)?
    } else {
        d.assets.iter().filter(|a| a.format_3d.is_some()).map(|a| a.id).collect()
    };
    if ids.is_empty() {
        return Err(bad(C, "no 3D assets yet: collect an object with a 3D effect first (assets.add3D)"));
    }
    let folder = text_param(p, "folder", C)?.filter(|f| !f.is_empty());
    let zip = switch_or(p, "zip", false, C)?;
    switch_or(p, "acknowledgeLoss", false, C)?;
    let lossy = lossy_source(s.doc()?, p);
    let size = texture_size_param(p, C)?;
    let export = MeshExport {
        doc: d.clone(),
        ids,
        size,
        zip,
        folder: folder.map(str::to_string),
        trim_inner_lobes: trims_inner_lobes(),
        colors: cms::active(),
        document_fonts: s.doc()?.document_fonts(),
    };
    if let Some(slot) = &mut s.mesh_hand_off {
        *slot = Some(export);
        return Ok(Value::Null);
    }
    let made = export.make()?;
    let Some(dir) = folder else { return Ok(made.returned()) };
    let paths = made.paths(dir);
    check_replaceable(paths.iter().map(String::as_str))?;
    let replaced = replaced(s.replace_check.as_ref(), paths.iter().map(String::as_str));
    if !replaced.is_empty() {
        return Ok(replaces_reply(&replaced));
    }
    if let Some(source) = &lossy {
        check_files_not_lossy_overwrite(source, paths.iter().map(String::as_str), C)?;
    }
    // A cancel during the checks makes no folder, and one while the folder is made writes no file.
    cancel::check()?;
    create_dir(dir)?;
    cancel::check()?;
    // The files belong together: a cancel stops the first one until it is put in place, and none
    // of the others.
    let token = cancel::CancelToken::new();
    for (i, (path, (_, bytes))) in paths.iter().zip(&made.files).enumerate() {
        let write = || super::fileio::write_export_file(path, bytes, s.replace_check.as_ref(), lossy.as_ref().map(|source| (source, C)));
        if !(if i == 0 { write() } else { cancel::scope(&token, None, write) })? {
            return Ok(replaces_reply(std::slice::from_ref(path)));
        }
    }
    Ok(made.written(dir))
}

/// What a step of a [`MeshExport`] is called in its progress reports ([`cancel::progress`]): one
/// step for each 3D asset.
pub const ASSET_STEP: &str = "Making the 3D assets";

/// An `assets.export3D` as the command takes it from the session: its params, checked, and the
/// document as it is then ([`Session::prepare_mesh_export`]). [`MeshExport::write`] makes its files
/// without the session, on any thread.
pub struct MeshExport {
    doc: Arc<Document>,
    ids: Vec<u64>,
    /// The pixels along the longer side of each texture.
    size: u32,
    zip: bool,
    folder: Option<String>,
    /// Whether to trim inner stroke lobes, as set when the export was prepared.
    trim_inner_lobes: bool,
    /// The color settings with the document's profiles, as they were then.
    colors: Arc<Cms>,
    /// The fonts that came with the document, kept when it closes before the files are made.
    document_fonts: Option<Arc<super::documentfonts::DocumentFonts>>,
}

impl Session {
    /// Run `assets.export3D` with `params` as a command (checked and journaled as any other) that
    /// makes and writes nothing → the export it prepared, whose files [`MeshExport::write`] makes
    /// (the Asset Export panel does this on the background thread with Background Export on).
    pub fn prepare_mesh_export(&mut self, params: &Value) -> Result<MeshExport> {
        const C: &str = "assets.export3D";
        self.mesh_hand_off = Some(None);
        let r = self.execute(C, params);
        let handed = self.mesh_hand_off.take().flatten();
        // Every run that succeeds hands one over.
        r.and_then(|_| handed.ok_or_else(|| bad(C, "nothing to export")))
    }
}

impl MeshExport {
    /// Keep the document fonts alive until the caller releases its staging lock.
    pub fn document_fonts(&self) -> Option<Arc<super::documentfonts::DocumentFonts>> {
        self.document_fonts.clone()
    }

    /// Make every file, then give each to `writer` by its path in the export folder (by its name
    /// without a folder) → the reply of `assets.export3D`. It makes no folder and does not look at
    /// the files that are there, among them the one the document was read from: `writer` keeps the
    /// files, and the caller asks about those before it writes them. It reports one progress step
    /// for each asset ([`ASSET_STEP`]). A cancel stops it between the pictures and the assets, and
    /// `writer` then gets no file.
    pub fn write(&self, writer: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
        let made = self.make()?;
        match self.folder.as_deref() {
            Some(dir) => {
                for (path, (_, bytes)) in made.paths(dir).iter().zip(&made.files) {
                    writer(path, bytes)?;
                }
                Ok(made.written(dir))
            }
            None => {
                for (name, bytes) in &made.files {
                    writer(name, bytes)?;
                }
                Ok(made.returned())
            }
        }
    }

    /// The files, all of them, in the document's own colors and composite fonts whichever document
    /// is in front: a canceled export has none.
    fn make(&self) -> Result<MadeMeshes> {
        const C: &str = "assets.export3D";
        let d = &*self.doc;
        let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts);
        let ((files, mut warnings), budget) = cms::with_active(self.colors.clone(), || {
            with_trim_inner_lobes(self.trim_inner_lobes, || TextureBudget::export(|budget| meshes_3d(d, &self.ids, self.size, budget)))
        })?;
        if budget.plain {
            warnings.push("Some gradients and patterns are exported as one color: their pictures pass the export's size limits".into());
        }
        if budget.averaged {
            warnings.push("Some gradients and patterns are exported as one color: their kind or place has no picture on a 3D surface".into());
        }
        if budget.covered {
            warnings.push("Graphics on a surface with a library material are left out: the surface shows the material's own maps".into());
        }
        if budget.unmapped {
            warnings.push("Map Art past an object's drawing limits is left out: simplify the symbols' art or map fewer surfaces".into());
        }
        warnings.sort();
        warnings.dedup();
        let made = if self.zip {
            let archive = super::fileio::zip::store(&files).map_err(|e| bad(C, e))?;
            // "-3D" keeps it apart from the picture assets' ZIP, which is named after the document.
            let name = Some(safe_file_name(&d.title)).filter(|t| !t.is_empty()).map_or_else(|| "3D Assets.zip".into(), |t| format!("{t}-3D.zip"));
            MadeMeshes { files: vec![(name, archive)], zipped: Some(files.into_iter().map(|(name, _)| name).collect()), warnings }
        } else {
            MadeMeshes { files, zipped: None, warnings }
        };
        cancel::check()?;
        Ok(made)
    }
}

/// Files as (name, bytes).
type NamedFiles = Vec<(String, Vec<u8>)>;

/// The files a [`MeshExport`] made.
struct MadeMeshes {
    files: NamedFiles,
    /// The names of the files in the ZIP, when `files` is that one ZIP.
    zipped: Option<Vec<String>>,
    warnings: Vec<String>,
}

impl MadeMeshes {
    /// The path of each file in the folder `dir`.
    fn paths(&self, dir: &str) -> Vec<String> {
        self.files.iter().map(|(name, _)| format!("{dir}/{name}")).collect()
    }

    /// The reply of `assets.export3D` once the files are in the folder `dir`.
    fn written(&self, dir: &str) -> Value {
        let paths = self.paths(dir);
        self.warned(match (&self.zipped, self.files.as_slice()) {
            (Some(names), [(_, archive)]) => json!({ "path": paths[0], "bytes": archive.len(), "files": names }),
            _ => json!({ "files": paths }),
        })
    }

    /// The reply of `assets.export3D` that holds the files themselves.
    fn returned(&self) -> Value {
        self.warned(match (&self.zipped, self.files.as_slice()) {
            (Some(names), [(name, archive)]) => {
                json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(archive), "bytes": archive.len(), "files": names })
            }
            (_, files) => {
                let files: Vec<Value> =
                    files.iter().map(|(name, bytes)| json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) })).collect();
                json!({ "files": files })
            }
        })
    }

    fn warned(&self, mut reply: Value) -> Value {
        if !self.warnings.is_empty() {
            reply["warnings"] = json!(self.warnings);
        }
        reply
    }
}

/// The files of 3D assets `ids` as `assets.export3D` writes them, with textures of
/// `size` pixels counted in `budget`, and the warnings of their library materials. It reports a
/// step for each asset ([`ASSET_STEP`]), and a cancel stops it.
fn meshes_3d(d: &Document, ids: &[u64], size: u32, budget: &mut TextureBudget) -> Result<(NamedFiles, Vec<String>)> {
    let shown = ids.iter().filter_map(|id| d.asset(*id)).flat_map(|a| &a.nodes).filter_map(|node| d.node(*node));
    // The steps that reading placed files reports are not assets.
    let d = &*cancel::quiet(|| vectorcraft_render::effects::three_d_document(d, shown));
    // Every file's name, compared without case: a later file that would take one gets -2, -3…
    let mut taken: HashSet<String> = HashSet::new();
    let mut reads = TextureReads::default();
    let mut files: NamedFiles = vec![];
    let mut material_warnings = vec![];
    for (done, id) in ids.iter().enumerate() {
        cancel::progress(done as u64, ids.len() as u64, ASSET_STEP);
        cancel::check()?;
        let Some(a) = d.asset(*id) else { continue };
        // The steps that the asset's effects and pictures report are not assets. Work that a cancel
        // stops may fail with an error of its own.
        let (made, warnings) = cancel::quiet(|| mesh_3d(d, a, size, budget, &mut reads, &taken))
            .map_err(|e| if cancel::is_cancelled() { EngineError::Cancelled } else { e })?;
        material_warnings.extend(warnings);
        taken.extend(made.iter().map(|(n, _)| n.to_lowercase()));
        files.extend(made);
    }
    Ok((files, material_warnings))
}

/// The files of the 3D asset `a`, with names that are not in `taken`, and the warnings of its
/// library materials ([`meshes_3d`]).
fn mesh_3d<'a>(
    d: &'a Document,
    a: &ExportAsset,
    size: u32,
    budget: &mut TextureBudget,
    reads: &mut TextureReads<'a>,
    taken: &HashSet<String>,
) -> Result<(NamedFiles, Vec<String>)> {
    const C: &str = "assets.export3D";
    let format = a.format_3d.as_deref().unwrap_or(DEFAULT_FORMAT_3D);
    let nodes = a.nodes.iter().map(|node| d.node(*node).ok_or_else(|| bad(C, format!("no such object {0}", node.0)))).collect::<Result<Vec<_>>>()?;
    let refused = |e: String| bad(C, format!("{} can't be exported in 3D: {e}", a.name));
    // The asset's objects share one budget of triangles.
    let (mut parts, unmapped) = vectorcraft_render::effects::three_d_meshes_to_export(d, nodes).map_err(refused)?;
    budget.unmapped |= unmapped;
    let mut pictures = textures(d, &parts, size, budget, reads).map_err(refused)?;
    let on_maps = pictures.iter_mut().map(|p| p.as_mut().filter(|t| t.map_art).map(|t| &mut t.uv));
    vectorcraft_render::effects::divide_mapped(&mut parts, on_maps);
    let library = LibrarySurfaces::new(d, format, &parts, &pictures).map_err(refused)?;
    let images = library.as_ref().map_or_else(|| image_maps(&pictures), LibrarySurfaces::image_maps);
    let base = Some(safe_file_name(&a.name)).filter(|b| !b.is_empty()).unwrap_or_else(|| "Asset".into());
    let mut stem = base.clone();
    let mut k = 1;
    loop {
        let names = mesh_file_names(&stem, format, &images).map_err(|e| bad(C, e))?;
        if names.iter().all(|n| !taken.contains(&n.to_lowercase())) {
            break;
        }
        k += 1;
        stem = format!("{base}-{k}");
    }
    mesh_files_in(&stem, format, &parts, &pictures, library).map_err(|e| bad(C, e))
}

/// Param `textureSize` of command `cmd`: the pixels along the longer side of each face's texture,
/// [`TEXTURE_SIZE`] when it is not given.
fn texture_size_param(p: &Value, cmd: &str) -> Result<u32> {
    let key = "textureSize";
    let (lo, hi) = TEXTURE_SIZES;
    match p.get(key) {
        None | Some(Value::Null) => Ok(TEXTURE_SIZE),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (lo..=hi).contains(n))
            .ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number of pixels from {lo} to {hi}"))),
    }
}

/// The asset ids of param `key`.
fn asset_ids(p: &Value, key: &str, cmd: &str) -> Result<Vec<u64>> {
    let ids = p.get(key).and_then(Value::as_array).ok_or_else(|| bad(cmd, format!("`{key}` must be an array of asset ids (see assets.list)")))?;
    ids.iter().map(|v| v.as_u64().ok_or_else(|| bad(cmd, format!("{v} is not an asset id")))).collect()
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.remove";
    let ids = asset_ids(p, "assets", C)?;
    let n = s.doc()?.doc.assets.iter().filter(|a| ids.contains(&a.id)).count();
    if n == 0 {
        return Err(bad(C, "no such assets (see assets.list)"));
    }
    s.edit("Remove Asset", |d, _| {
        d.assets.retain(|a| !ids.contains(&a.id));
        Ok(json!({ "removed": n }))
    })
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.rename";
    let id = p.get("asset").and_then(Value::as_u64).ok_or_else(|| bad(C, "`asset` is the asset id (see assets.list)"))?;
    let name = str_param(p, "name").and_then(clean_name).ok_or_else(|| bad(C, "give the asset a name"))?;
    let at = s.doc()?.doc.assets.iter().position(|a| a.id == id).ok_or_else(|| bad(C, format!("no asset {id}")))?;
    s.edit("Rename Asset", |d, _| {
        if let Some(a) = d.assets.get_mut(at) {
            a.name = name;
        }
        ok()
    })
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let d = &st.doc;
    if d.assets.is_empty() {
        return Ok(json!({ "assets": [] }));
    }
    let nodes: Vec<NodeId> = d.assets.iter().flat_map(|a| a.nodes.iter().copied()).collect();
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let crops = OutputCrops::of(d, &nodes, super::links::LinkBase::of(st));
    let rows: Vec<Value> = d
        .assets
        .iter()
        .map(|a| {
            let bounds = crops.crop(&a.nodes);
            json!({
                "id": a.id,
                "name": a.name,
                "nodes": a.nodes.iter().map(|n| n.0).collect::<Vec<_>>(),
                "bounds": bounds.map(|b| [b.x0, b.y0, b.width(), b.height()]),
                "format3D": a.format_3d,
            })
        })
        .collect();
    Ok(json!({ "assets": rows }))
}

/// The shared export settings of the document (the [`SCREEN_SETTINGS_KEYS`] it has).
fn shared_settings(s: &Session) -> Result<Map<String, Value>> {
    let saved = readable_screen_settings(s.doc()?.doc.export_settings.clone());
    Ok(SCREEN_SETTINGS_KEYS.iter().filter_map(|k| Some((k.to_string(), saved.get(*k).filter(|v| !v.is_null())?.clone()))).collect())
}

/// `base` with the settings of `p` over it: a given value replaces (null removes) the saved one;
/// formats drop a saved preset and a preset (`""`: none) saved formats.
fn overlay(base: &mut Map<String, Value>, p: &Map<String, Value>) {
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    if given("formats") && !p.contains_key("preset") {
        base.remove("preset");
    }
    if given("preset") && !p.contains_key("formats") {
        base.remove("formats");
    }
    for (k, v) in p {
        match v {
            Value::Null => _ = base.remove(k),
            Value::String(id) if k == "preset" && id.is_empty() => _ = base.remove(k),
            v => _ = base.insert(k.clone(), v.clone()),
        }
    }
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    let q = export_params(s, p)?;
    export_screens(s, &q, p).map_err(|e| of_cmd(EXPORT, e))
}

/// The paths, relative to the export folder, of the row files `assets.export` with params `p` writes,
/// in the order it writes them. Rows that make the same file write it once. The export reply also
/// lists the images linked by DXF and DWG drawings. This function encodes and writes nothing.
/// The Asset Export panel's web build downloads one file as itself and several as one ZIP.
pub fn export_file_names(s: &Session, p: &Value) -> Result<Vec<String>> {
    screen_file_names_of(s, &export_params(s, p)?).map_err(|e| of_cmd(EXPORT, e))
}

const EXPORT: &str = "assets.export";

/// The params `assets.export` with params `p` writes with: the document's shared export settings
/// with `p` over them, and every asset that is not 3D when `p` names none.
fn export_params(s: &Session, p: &Value) -> Result<Value> {
    let mut q = shared_settings(s)?;
    if let Some(o) = p.as_object() {
        overlay(&mut q, o);
    }
    let d = &s.doc()?.doc;
    // Create Sub-folders off puts every file in the folder itself, mobile and density rows too. A saved folder per
    // format or item is kept with it off, and stays unless `p` itself turns it off. The shared settings leave
    // `folders` out, so it is read from the document.
    if q.get("subfolders").and_then(Value::as_bool) == Some(false) && p.get("folders").is_none() {
        let saved = d.export_settings.get("folders").and_then(Value::as_str);
        let sorted = saved.filter(|folders| p["subfolders"] != false && *folders != "rows");
        q.insert("folders".into(), json!(sorted.unwrap_or("none")));
    }
    // 3D assets are written as mesh files, by assets.export3D: the export refuses one it is given.
    if !q.contains_key("assets") {
        let all: Vec<u64> = d.assets.iter().filter(|a| a.format_3d.is_none()).map(|a| a.id).collect();
        if all.is_empty() {
            return Err(bad(EXPORT, "no assets yet: collect art for export first (assets.add)"));
        }
        q.insert("assets".into(), json!(all));
    }
    Ok(Value::Object(q))
}

fn settings_set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "assets.settings.set";
    let o = p.as_object().ok_or_else(|| bad(C, "give the settings to change, e.g. {\"formats\": [{\"format\": \"png\", \"scale\": \"2x\"}]}"))?;
    if let Some(k) = o.keys().find(|k| !SCREEN_SETTINGS_KEYS.contains(&k.as_str()) && !matches!(k.as_str(), "exportPreset" | "openLocation")) {
        return Err(bad(C, format!("`{k}` isn't an export setting: {}, openLocation", SCREEN_SETTINGS_KEYS.join(", "))));
    }
    for k in ["subfolders", "artboardSize", "openLocation"] {
        if o.get(k).is_some_and(|v| !v.is_boolean() && !v.is_null()) {
            return Err(bad(C, format!("`{k}` is true or false")));
        }
    }
    let mut settings = readable_screen_settings(s.doc()?.doc.export_settings.clone());
    let mut given = o.clone();
    // Use Artboard Size and Open Location after Export set without other settings in a document without settings
    // leave Create Sub-folders as Export for Screens opens on it: as the last export left it, else on.
    let leaves_folders = |(k, v): (&String, &Value)| matches!(k.as_str(), "artboardSize" | "openLocation") && v.is_boolean();
    if settings.is_empty() && !o.is_empty() && o.iter().all(leaves_folders) {
        settings.extend(first_screen_folders(&s.prefs));
    }
    if let Some(name) = given.remove("exportPreset") {
        let name = name.as_str().ok_or_else(|| bad(C, "`exportPreset` is the name of a preset of document.exportPresets.list"))?;
        with_screen_export_preset(s, C, &mut settings, name)?;
    }
    // Create Sub-folders is Export for Screens' folder per row: the dialog opens on the choice.
    // Turned off on its own (the panel menu), it also ends a remembered folder per format or item;
    // with an export preset, that preset's folder per format or item stays.
    let folders = settings.get("folders").and_then(Value::as_str).map(str::to_string);
    let sorted = folders.as_deref().is_some_and(|f| f != "none");
    match given.get("subfolders").and_then(Value::as_bool) {
        Some(true) => _ = settings.insert("folders".into(), json!("rows")),
        Some(false) if folders.as_deref() == Some("rows") || (sorted && !o.contains_key("exportPreset")) => {
            _ = settings.insert("folders".into(), json!("none"))
        }
        _ => {}
    }
    overlay(&mut settings, &given);
    check_screen_settings(s, &Value::Object(settings.clone())).map_err(|e| of_cmd(C, e))?;
    store_screen_settings(s, settings)?;
    Ok(json!({ "settings": shared_settings(s)? }))
}
