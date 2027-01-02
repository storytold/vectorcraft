#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
use std::path::Path;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Effect, MaterialPreset, Node, SurfaceMaterial};
use vectorcraft_render::effects;

use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd, fileio, has_doc, switch_or, text_param};

#[cfg(not(target_arch = "wasm32"))]
pub mod ambientcg;
mod formats;
pub(crate) mod gltf;
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
mod package;

struct Exported {
    bytes: Vec<u8>,
    warnings: Vec<String>,
}

#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
fn export_package(doc: &Document, preset: &MaterialPreset) -> formats::ReadResult<Exported> {
    package::package(doc, preset)
}

#[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
const ARCHIVES_UNAVAILABLE: &str = "Material archives require the material-archives feature on this target";

#[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
fn export_package(_: &Document, _: &MaterialPreset) -> formats::ReadResult<Exported> {
    Err(ARCHIVES_UNAVAILABLE.into())
}

/// Maximum encoded material file or texture-map size before base64 transport.
pub const MAX_IMPORT_BYTES: usize = formats::MAX_BYTES;

const C: &str = "material";
const LIBRARY_SUFFIX: &str = ".vcmaterial.zip";

pub(super) fn specs() -> Vec<CommandSpec> {
    let specs = vec![
        cmd!(query "material.list", "Materials", [], None, "{} → {materials, builtIn} document materials and built-in surfaces", has_doc, list),
        cmd!(query "material.get", "Material Properties", [], None, "{name, builtIn?: false} → the material's editable surface and map references", has_doc, get),
        cmd!(
            "material.new",
            "New Material",
            [],
            None,
            "{name, surface?: {roughness, metallic, baseColor?, maps?, repeat?, rotation?: degrees counterclockwise in texture coordinates, offset?}} save a surface in the document library as one undo step → {name}",
            has_doc,
            new
        ),
        cmd!(
            "material.set",
            "Material Properties",
            [],
            None,
            "{name, surface} replace a document library material's surface, with existing map keys; applied copies keep their own values → {name}",
            has_doc,
            set
        ),
        cmd!(
            "material.setMap",
            "Replace Material Map",
            [],
            None,
            "{name, role: baseColor|roughness|metallic|normal|ambientOcclusion|height|opacity|emissive, path? | dataBase64? | clear?: true, normalYDown?: false, linear?: false} change a library material texture as one undo step → {name}",
            has_doc,
            set_map
        ),
        cmd!("material.rename", "Rename Material", [], None, "{name, newName} rename a document library entry → {name}", has_doc, rename),
        cmd!(
            "material.delete",
            "Delete Material",
            [],
            None,
            "{name} remove a document library entry; art that already uses it keeps the applied surface → {name}",
            has_doc,
            delete
        ),
        cmd!(
            "material.import",
            "Import Material…",
            [],
            None,
            "{path: material file or texture folder, materialName?} or {dataBase64: file bytes, name: file name, materialName?} import a texture-set ZIP/folder/image, MaterialX document, glTF or GLB as an editable document material → {name, warnings}",
            has_doc,
            import
        ),
        cmd!(
            "material.apply",
            "Apply Material",
            [],
            None,
            "{name, builtIn?: false, ids?|id?} apply a copy of a library surface to each selected or targeted modern 3D effect, adding Extrude & Bevel if it has none, as one undo step. Surfaces with a base color, a texture or emission and unlit ones use Rendered mode. An object that can be drawn neither as an image nor with its shaded faces is refused → {ids, warning?: why an object shows its shaded faces, in the material's color, in place of the image; a gradient or pattern stays as it is when the material has no base color}",
            has_doc,
            apply
        ),
        cmd!(
            "material.clear",
            "Clear Material",
            [],
            None,
            "{ids?|id?} remove the applied library surface and restore default Roughness and Metallic for the selected or targeted 3D effects. An object that is drawn now and could not be drawn with its own paints is refused → {ids, warning?: why an object shows its shaded faces in place of the image}",
            has_doc,
            clear
        ),
        cmd!(query "material.export", "Export Material…", [], None, "{name, builtIn?: false, format?: zip|mtlx|gltf|glb (zip and mtlx both produce a ZIP package of texture files and a MaterialX document), path?} export the material, or return dataBase64 without a path → {bytes, warnings, path?|dataBase64?}", has_doc, export),
        cmd!(query "material.library.list", "Material Library", [], None, "{} → {materials, available} materials installed in the user's local library", always, library_list),
        cmd!(
            "material.library.save",
            "Add to Material Library",
            [],
            None,
            "{name, builtIn?: false} save a material to the user's library as a new package → {id, warnings}",
            has_doc,
            library_save
        ),
        cmd!(
            "material.library.load",
            "Add to Document Materials",
            [],
            None,
            "{id} import an installed material into the active document → {name, warnings}",
            has_doc,
            library_load
        ),
        cmd!(
            "material.library.remove",
            "Remove from Material Library",
            [],
            None,
            "{id} remove the selected installed package from the user's library; existing document materials are independent → {id}",
            always,
            library_remove
        ),
    ];
    #[cfg(not(target_arch = "wasm32"))]
    let specs = specs.into_iter().chain(ambientcg::specs()).collect();
    specs
}

fn name<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    text_param(p, key, C)?.ok_or_else(|| bad(C, format!("missing {key}")))
}

pub fn builtins() -> Vec<MaterialPreset> {
    [
        ("Matte", 1.0, 0.0, None),
        ("Plastic", 0.35, 0.0, None),
        ("Glossy", 0.12, 0.0, None),
        ("Brushed Metal", 0.6, 1.0, None),
        ("Gold", 0.28, 1.0, Some([1.0, 0.71, 0.25, 1.0])),
        ("Rubber", 0.85, 0.0, None),
    ]
    .into_iter()
    .map(|(name, roughness, metallic, base_color)| MaterialPreset {
        name: name.into(),
        surface: SurfaceMaterial { roughness, metallic, base_color, ..Default::default() },
        source: None,
    })
    .collect()
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"materials": &*s.doc()?.doc.materials, "builtIn": builtins()}))
}

fn find(s: &Session, p: &Value) -> Result<MaterialPreset> {
    let name = name(p, "name")?;
    let material =
        if switch_or(p, "builtIn", false, C)? { builtins().into_iter().find(|m| m.name == name) } else { s.doc()?.doc.material(name).cloned() };
    material.ok_or_else(|| bad(C, format!("unknown material {name:?}")))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    Ok(json!(find(s, p)?))
}

fn surface(p: &Value, default: bool) -> Result<SurfaceMaterial> {
    match p.get("surface") {
        Some(v) if v.is_object() => serde_json::from_value(v.clone()).map_err(|e| bad(C, e.to_string())),
        None if default => Ok(SurfaceMaterial::default()),
        _ => Err(bad(C, "give an object for surface")),
    }
}

fn check(doc: &Document, preset: &MaterialPreset) -> Result<()> {
    if !preset.valid() {
        return Err(bad(C, "invalid material name or surface"));
    }
    if preset.surface.maps.values().any(|map| !doc.images.contains_key(&map.key)) {
        return Err(bad(C, "the material names a missing image resource"));
    }
    Ok(())
}

fn new(s: &mut Session, p: &Value) -> Result<Value> {
    let material = MaterialPreset { name: name(p, "name")?.into(), surface: surface(p, true)?, source: None };
    let doc = &s.doc()?.doc;
    check(doc, &material)?;
    if doc.material(&material.name).is_some() || doc.materials.len() >= MaterialPreset::MAX {
        return Err(bad(C, "duplicate material name or full library"));
    }
    let name = material.name.clone();
    s.edit("New Material", |doc, _| {
        doc.materials.push(material);
        Ok(())
    })?;
    Ok(json!({"name": name}))
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let name = name(p, "name")?;
    let mut material = s.doc()?.doc.material(name).cloned().ok_or_else(|| bad(C, "unknown material"))?;
    material.surface = surface(p, false)?;
    check(&s.doc()?.doc, &material)?;
    s.edit("Material Properties", |doc, _| {
        let old = doc.materials.iter_mut().find(|m| m.name == name).ok_or_else(|| bad(C, "unknown material"))?;
        *old = material;
        Ok(())
    })?;
    Ok(json!({"name": name}))
}

fn set_map(s: &mut Session, p: &Value) -> Result<Value> {
    let name = name(p, "name")?;
    let mut preset = s.doc()?.doc.material(name).cloned().ok_or_else(|| bad(C, "unknown material"))?;
    let role: vectorcraft_doc::MaterialMapRole =
        serde_json::from_value(p.get("role").cloned().unwrap_or(Value::Null)).map_err(|_| bad(C, "invalid material map role"))?;
    let clear = switch_or(p, "clear", false, C)?;
    let path = text_param(p, "path", C)?;
    let encoded = text_param(p, "dataBase64", C)?;
    let mut images = std::collections::BTreeMap::new();
    match (clear, path, encoded) {
        (true, None, None) => {
            preset.surface.maps.remove(&role);
        }
        (false, path, encoded) => {
            let data = match (path, encoded) {
                (Some(path), None) => read_bounded(path, formats::MAX_BYTES)?,
                (None, Some(encoded)) if vectorcraft_format::base64_decoded_len(encoded) <= formats::MAX_BYTES as u64 => {
                    vectorcraft_format::base64_decode(encoded).ok_or_else(|| bad(C, "invalid dataBase64"))?
                }
                _ => return Err(bad(C, "give a path or image data within the size limit")),
            };
            preset.surface.maps.remove(&role);
            let mut imported = formats::Imported { preset, images, warnings: vec![] };
            imported.map(role, data, switch_or(p, "linear", false, C)?).map_err(|e| bad(C, e))?;
            preset = imported.preset;
            images = imported.images;
            use vectorcraft_doc::MaterialMapRole as Role;
            if role == Role::Normal {
                preset.surface.normal_y_down = switch_or(p, "normalYDown", false, C)?;
            }
            if role == Role::Metallic && preset.surface.metallic == 0.0 {
                preset.surface.metallic = 1.0;
            }
            if role == Role::Emissive && preset.surface.emissive == [0.0; 3] {
                preset.surface.emissive = [1.0; 3];
            }
            if role == Role::BaseColor && preset.surface.base_color.is_none() {
                preset.surface.base_color = Some([1.0; 4]);
            }
        }
        _ => return Err(bad(C, "clear cannot be combined with a map source")),
    }
    let doc = &s.doc()?.doc;
    if !preset.valid() || images.iter().any(|(key, blob)| doc.images.get(key).is_some_and(|existing| existing != blob)) {
        return Err(bad(C, "invalid material map or conflicting image resource"));
    }
    s.edit("Material Map", |doc, _| {
        doc.images.extend(images);
        let material = doc.materials.iter_mut().find(|m| m.name == name).ok_or_else(|| bad(C, "unknown material"))?;
        *material = preset;
        Ok(())
    })?;
    Ok(json!({"name": name}))
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    let old_name = name(p, "name")?;
    let new_name = name(p, "newName")?;
    let doc = &s.doc()?.doc;
    let mut renamed = doc.material(old_name).cloned().ok_or_else(|| bad(C, "unknown material"))?;
    renamed.name = new_name.to_string();
    check(doc, &renamed)?;
    if old_name != new_name && doc.material(new_name).is_some() {
        return Err(bad(C, "duplicate material name"));
    }
    s.edit("Rename Material", |doc, _| {
        let material = doc.materials.iter_mut().find(|m| m.name == old_name).ok_or_else(|| bad(C, "unknown material"))?;
        *material = renamed;
        Ok(())
    })?;
    Ok(json!({"name": new_name}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    let name = name(p, "name")?;
    if s.doc()?.doc.material(name).is_none() {
        return Err(bad(C, "unknown material"));
    }
    s.edit("Delete Material", |doc, _| {
        doc.materials.retain(|m| m.name != name);
        // The image resources may still be referenced by applied surfaces. Native save retains
        // the resources that are in use, as with other image resources.
        Ok(())
    })?;
    Ok(json!({"name": name}))
}

fn read_bounded(path: &str, max: usize) -> Result<Vec<u8>> {
    fileio::with_read_limit(max, || fileio::read_file(path))
}

#[cfg(not(target_arch = "wasm32"))]
fn relative(root: &Path, name: &str) -> formats::ReadResult<Vec<u8>> {
    if name.is_empty() || name.contains(':') || craft_zip::has_traversal_component(name) {
        return Err("Unsafe material texture reference".into());
    }
    let root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let path = root.join(name.replace('\\', "/"));
    let real = std::fs::canonicalize(&path).map_err(|e| e.to_string())?;
    if !real.starts_with(&root) {
        return Err("Material texture reference leaves its source folder".into());
    }
    read_bounded(&real.to_string_lossy(), formats::MAX_BYTES).map_err(|e| e.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn import_path(path: &str) -> Result<formats::Imported> {
    fileio::may_read(path)?;
    let source = Path::new(path);
    if std::fs::metadata(source).is_ok_and(|m| m.is_dir()) {
        let (entries, truncated) = fileio::list_dir(path, 4096)?;
        if truncated {
            return Err(bad(C, "too many files in the texture folder"));
        }
        let files: Vec<String> = entries.iter().filter(|e| e["kind"] == "file").filter_map(|e| e["name"].as_str().map(str::to_string)).collect();
        return formats::texture_set(&files, |name| relative(source, name)).map_err(|e| bad(C, e));
    }
    let bytes = read_bounded(path, formats::MAX_BYTES)?;
    let parent = source.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    formats::import(path, bytes, |name| relative(parent, name)).map_err(|e| bad(C, e))
}

#[cfg(target_arch = "wasm32")]
fn import_path(_: &str) -> Result<formats::Imported> {
    Err(bad(C, "no file system here; provide file data"))
}

fn import(s: &mut Session, p: &Value) -> Result<Value> {
    let path = text_param(p, "path", C)?;
    let encoded = text_param(p, "dataBase64", C)?;
    let imported = match (path, encoded) {
        (Some(path), None) => import_path(path)?,
        (None, Some(encoded)) => {
            if vectorcraft_format::base64_decoded_len(encoded) > formats::MAX_BYTES as u64 {
                return Err(bad(C, "material data exceeds the size limit"));
            }
            let bytes = vectorcraft_format::base64_decode(encoded).ok_or_else(|| bad(C, "invalid dataBase64"))?;
            formats::import(name(p, "name")?, bytes, |_| Err("The file needs external images; import the source from its folder or as a ZIP".into()))
                .map_err(|e| bad(C, e))?
        }
        _ => return Err(bad(C, "give either path or dataBase64 and name")),
    };
    install(s, imported, text_param(p, "materialName", C)?)
}

fn install(s: &mut Session, mut imported: formats::Imported, name: Option<&str>) -> Result<Value> {
    if let Some(name) = name {
        imported.preset.name = name.to_string();
    }
    let doc = &s.doc()?.doc;
    if !imported.preset.valid() {
        return Err(bad(C, "invalid material name or surface"));
    }
    let base = imported.preset.name.clone();
    if doc.material(&base) == Some(&imported.preset) && imported.images.iter().all(|(key, blob)| doc.images.get(key) == Some(blob)) {
        return Ok(json!({"name": base, "warnings": imported.warnings}));
    }
    if doc.materials.len() >= MaterialPreset::MAX {
        return Err(bad(C, "the Materials library is full"));
    }
    if doc.material(&base).is_some() {
        imported.preset.name = (2..=MaterialPreset::MAX + 1)
            .map(|n| {
                let suffix = format!(" {n}");
                let end = base.floor_char_boundary(MaterialPreset::MAX_NAME_BYTES - suffix.len());
                format!("{}{suffix}", &base[..end])
            })
            .find(|name| doc.material(name).is_none())
            .ok_or_else(|| bad(C, "no free material name"))?;
    }
    if !imported.preset.valid() {
        return Err(bad(C, "invalid material name"));
    }
    if imported.images.iter().any(|(key, blob)| doc.images.get(key).is_some_and(|existing| existing != blob)) {
        return Err(bad(C, "a material image collides with an existing resource"));
    }
    let name = imported.preset.name.clone();
    let warnings = imported.warnings;
    s.edit("Import Material", |doc, _| {
        doc.images.extend(imported.images);
        doc.materials.push(imported.preset);
        Ok(())
    })?;
    Ok(json!({"name": name, "warnings": warnings}))
}

fn modern(effect: &Effect) -> bool {
    matches!(effect.id.as_str(), effects::EXTRUDE | effects::REVOLVE | effects::INFLATE | effects::ROTATE)
}

fn effect_at(node: &Node) -> Option<(Option<usize>, usize, &Effect)> {
    node.appearance
        .effects
        .iter()
        .enumerate()
        .map(|(index, fx)| (None, index, fx))
        .chain(
            node.appearance
                .items
                .iter()
                .enumerate()
                .flat_map(|(item, paint)| paint.effects().iter().enumerate().map(move |(index, effect)| (Some(item), index, effect))),
        )
        .find(|(_, _, effect)| effects::is_three_d(&effect.id))
}

fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    let surface = find(s, p)?.surface;
    apply_surface(s, p, Some(surface))
}

fn clear(s: &mut Session, p: &Value) -> Result<Value> {
    apply_surface(s, p, None)
}

/// An error when `n`, which a material has just put in Rendered mode, can be drawn neither as an image nor with its
/// shaded faces. The shaded faces show the material too, and a message about a texture is here one about the material
/// of another fill or stroke. A solid that can't be built is an error, and so are shaded faces that can't be drawn in
/// place of the image.
fn check_rendered(within: &Document, n: &Node) -> Result<()> {
    let Some(warning) = effects::own_rendered_warning(within, n) else { return Ok(()) };
    if !effects::rendered::shows_shaded_faces(&warning) {
        return Err(bad(C, warning));
    }
    if !super::effectcmd::draws_solids(within, n) {
        return Err(bad(C, vectorcraft_three_d::TOO_COMPLEX_SOLID));
    }
    Ok(())
}

fn apply_surface(s: &mut Session, p: &Value, surface: Option<SurfaceMaterial>) -> Result<Value> {
    let ids = super::appearance::edit_targets(s, p, C)?;
    if ids.is_empty() {
        return Err(bad(C, "select a 3D object or shape"));
    }
    let doc = &s.doc()?.doc;
    if surface.as_ref().is_some_and(|surface| surface.maps.values().any(|map| !doc.images.contains_key(&map.key))) {
        return Err(bad(C, "the material is missing a texture"));
    }
    if let Some(warning) = surface.as_ref().and_then(|surface| effects::rendered::unread_surface_texture(doc, surface)) {
        return Err(bad(C, warning));
    }
    let rendered = surface.as_ref().is_some_and(|s| s.base_color.is_some() || !s.maps.is_empty() || s.unlit || s.emissive != [0.0; 3]);
    let value = surface.as_ref().map_or_else(|| json!({"roughness": 1.0, "metallic": 0.0}), |s| json!(s));
    let mut changes = Vec::new();
    let within = effects::three_d_document(doc, ids.iter().filter_map(|id| doc.node(*id)));
    for &id in &ids {
        let node = doc.node(id).ok_or(EngineError::NoNode(id))?;
        let found = effect_at(node);
        let (item, index, mut effect, replace) = if let Some((item, index, effect)) = found {
            if !modern(effect) {
                return Err(bad(C, "remove the Classic 3D effect before applying a material"));
            }
            (item, index, effect.clone(), true)
        } else if surface.is_some() {
            let effect = effects::new_effect(effects::EXTRUDE, &Value::Null).ok_or_else(|| bad(C, "Extrude is unavailable"))?;
            (None, node.appearance.effects.len(), effect, false)
        } else {
            continue;
        };
        effect.params[effects::MATERIAL] = value.clone();
        if rendered {
            if !effect.params[effects::RENDER].is_object() {
                effect.params[effects::RENDER] = json!({});
            }
            effect.params[effects::RENDER]["mode"] = json!("rendered");
        }
        if effect.visible {
            effects::validate_three_d_at_in(Some(&within), node, &effect.id, &effect.params, (item, index)).map_err(|e| bad(C, e))?;
        } else {
            effects::validate_three_d_params(&effect.id, &effect.params).map_err(|e| bad(C, e))?;
        }
        let mut candidate = node.clone();
        let stack = candidate.appearance.effects_mut(item).ok_or_else(|| bad(C, "the effect's paint row is missing"))?;
        if replace {
            *stack.get_mut(index).ok_or_else(|| bad(C, "the effect is missing"))? = effect.clone();
        } else {
            stack.push(effect.clone());
        }
        if rendered {
            check_rendered(&within, &candidate)?;
        } else if replace && !super::effectcmd::draws_solids(&within, &candidate) && super::effectcmd::draws_solids(&within, node) {
            // The object keeps its render mode, and its faces get its own paints back, which can take too much memory.
            return Err(bad(C, vectorcraft_three_d::TOO_COMPLEX_SOLID));
        }
        if found.is_some_and(|(_, _, old)| old == &effect) {
            continue;
        }
        changes.push((id, item, index, effect, replace));
    }
    let changed: Vec<_> = changes.iter().map(|(id, ..)| id.0).collect();
    if !changes.is_empty() {
        s.edit(if surface.is_some() { "Apply Material" } else { "Clear Material" }, |doc, _| {
            for (id, item, index, effect, replace) in changes {
                let node = doc.node_mut(id).ok_or(EngineError::NoNode(id))?;
                let stack = node.appearance.effects_mut(item).ok_or_else(|| bad(C, "the effect's paint row is missing"))?;
                if replace {
                    *stack.get_mut(index).ok_or_else(|| bad(C, "the effect is missing"))? = effect;
                } else {
                    stack.push(effect);
                }
            }
            Ok(())
        })?;
    }
    super::effectcmd::with_render_warning(s, &ids, json!({"ids": changed}))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    let preset = find(s, p)?;
    let doc = &s.doc()?.doc;
    let exported = match text_param(p, "format", C)?.unwrap_or("zip") {
        "zip" | "mtlx" => export_package(doc, &preset),
        "gltf" => gltf::export(doc, &preset, true),
        "glb" => gltf::export(doc, &preset, false),
        _ => return Err(bad(C, "unknown material export format")),
    }
    .map_err(|e| bad(C, e))?;
    let mut result = json!({"bytes": exported.bytes.len(), "warnings": exported.warnings});
    if let Some(path) = text_param(p, "path", C)? {
        fileio::write_data_file(s, path, &exported.bytes, C)?;
        result["path"] = json!(path);
    } else {
        result["dataBase64"] = json!(vectorcraft_format::base64_encode(&exported.bytes));
    }
    Ok(result)
}

#[cfg(not(target_arch = "wasm32"))]
fn library_list(s: &mut Session, _: &Value) -> Result<Value> {
    let Some(dir) = &s.material_library_dir else { return Ok(json!({"available": false, "materials": []})) };
    match std::fs::metadata(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"available": true, "materials": []})),
        Err(error) => return Err(bad(C, format!("Cannot read the Materials library: {error}"))),
        Ok(meta) if !meta.is_dir() => return Err(bad(C, "The Materials library path is not a folder")),
        Ok(_) => {}
    }
    let (entries, truncated) = crate::file_access::unconfined(|| fileio::list_dir(dir, 4096))?;
    if truncated {
        return Err(bad(C, "The Materials library has too many entries to list"));
    }
    let materials: Vec<_> = entries
        .into_iter()
        .filter_map(|entry| {
            let id = entry["name"].as_str()?;
            let name = id.strip_suffix(LIBRARY_SUFFIX)?;
            (entry["kind"] == "file").then(|| json!({"id": id, "name": name}))
        })
        .collect();
    Ok(json!({"materials": materials, "available": true}))
}

#[cfg(target_arch = "wasm32")]
fn library_list(_: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"available": false, "materials": []}))
}

#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
fn library_path(s: &Session, id: &str) -> Result<String> {
    if !id.ends_with(LIBRARY_SUFFIX)
        || id.contains(['/', '\\', ':'])
        || craft_zip::has_traversal_component(id)
        || crate::file_access::is_device_name(id)
    {
        return Err(bad(C, "invalid material library identifier"));
    }
    let dir = s.material_library_dir.as_ref().ok_or_else(|| bad(C, "no user Materials library here"))?;
    Ok(Path::new(dir).join(id).to_string_lossy().into_owned())
}

#[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
fn library_path(_: &Session, _: &str) -> Result<String> {
    Err(bad(C, "no user Materials library here"))
}

fn library_save(s: &mut Session, p: &Value) -> Result<Value> {
    let preset = find(s, p)?;
    let package = export_package(&s.doc()?.doc, &preset).map_err(|e| bad(C, e))?;
    let id = super::swatchlib::library_file_name(&preset.name, "vcmaterial.zip");
    // Bound the whole component for portable filesystems. A stable suffix distinguishes
    // long names sharing the same prefix, and the package keeps the full preset name.
    let id = if id.len() > 255 {
        use sha2::Digest as _;
        let digest = vectorcraft_engine_base::to_hex(&sha2::Sha256::digest(preset.name.as_bytes()));
        let suffix = format!("~{digest}{LIBRARY_SUFFIX}");
        format!("{}{suffix}", &id[..id.floor_char_boundary(255 - suffix.len())])
    } else {
        id
    };
    let path = library_path(s, &id)?;
    let dir = s.material_library_dir.as_ref().ok_or_else(|| bad(C, "no user Materials library here"))?;
    crate::file_access::unconfined(|| {
        fileio::create_dir(dir)?;
        fileio::write_new_file(&path, &package.bytes)
    })?;
    Ok(json!({"id": id, "warnings": package.warnings}))
}

fn library_load(s: &mut Session, p: &Value) -> Result<Value> {
    let id = name(p, "id")?;
    let path = library_path(s, id)?;
    #[cfg(not(target_arch = "wasm32"))]
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return Err(bad(C, "the installed material is missing"));
    }
    let bytes = crate::file_access::unconfined(|| read_bounded(&path, formats::MAX_BYTES))?;
    let imported = formats::import(id, bytes, |_| Err("Missing material resource".into())).map_err(|e| bad(C, e))?;
    install(s, imported, None)
}

fn library_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let id = name(p, "id")?;
    let path = library_path(s, id)?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
            return Err(bad(C, "the installed material is missing"));
        }
        // The app's own folder: no root applies, but the script gate and the write guard do.
        crate::file_access::unconfined(|| {
            crate::file_access::check_write_unrecorded(&path).and_then(|()| std::fs::remove_file(&path).map_err(|e| e.to_string()))
        })
        .map_err(|e| bad(C, e))?;
        Ok(json!({"id": id}))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(bad(C, "no file system here"))
    }
}

#[cfg(test)]
mod tests;
