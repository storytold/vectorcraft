use std::borrow::Cow;
use std::sync::Arc;

use craft::behavior::{EditEvent, Selection, keyed};
use craft::host::{FileFilter, PickKind, PickRequest};
use craft::theme::Srgba;
use craft::ui::buttons::Button;
use craft::ui::contract::{ActivateOn, Bind, Entry, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Trigger, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::menu::Menu;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind, ParamRows};
use craft::ui::primitives::textures::{
    LoadFailure, LoadedPicture, Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::text::TextField;
use craft::ui::tile_grid::{Tile, TileGrid};
use craft::ui::value_drag::SliderScale;
use egui::{Color32, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{MaterialMapRole as Role, MaterialPreset, SurfaceMaterial};

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

#[derive(Default)]
pub(super) struct Model {
    drawing: Option<(u64, u64)>,
    selected: Option<(bool, String)>,
    installed: Option<Vec<(String, String)>>,
    selected_installed: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) source: super::material_source::Model,
}

pub(super) fn select_imported(app: &mut VectorcraftApp, name: &str) {
    app.three_d.library.drawing = app.session.active().map(|st| (st.uid, st.reverts));
    app.three_d.library.selected = Some((false, name.to_owned()));
}

fn run(app: &mut VectorcraftApp, command: &str, value: Value) -> Option<Value> {
    match app.run(command, value) {
        Ok(result) => {
            if let Some(warnings) = result["warnings"].as_array().filter(|w| !w.is_empty()) {
                app.status(warnings.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
            }
            Some(result)
        }
        Err(error) => {
            app.status(error);
            None
        }
    }
}

fn import(app: &mut VectorcraftApp, folder: bool) {
    super::finish(app);
    let request = if folder {
        PickRequest::folder("materials")
    } else {
        PickRequest::open("materials")
            .filter(tl!("Material files"), &["zip", "mtlx", "gltf", "glb", "png", "jpg", "jpeg", "tif", "tiff", "webp", "exr", "hdr"])
    };
    file_asks::ask(app, request, Owner::Document, |app, picked| {
        let Some(params) = file_asks::open_params(&picked) else { return Ok(Value::Null) };
        let result = app.run("material.import", Value::Object(params))?;
        if let Some(name) = result["name"].as_str() {
            app.three_d.library.selected = Some((false, name.to_owned()));
        }
        if let Some(warnings) = result["warnings"].as_array().filter(|w| !w.is_empty()) {
            app.status(warnings.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
        }
        Ok(result)
    });
}

fn replace_map(app: &mut VectorcraftApp, material: String, role: Role) {
    super::finish(app);
    let request = PickRequest::open("material-map").filter(tl!("Image files"), &["png", "jpg", "jpeg", "tif", "tiff", "webp", "exr", "hdr", "bmp"]);
    file_asks::ask(app, request, Owner::Document, move |app, picked| {
        let Some(mut params) = file_asks::open_params(&picked) else { return Ok(Value::Null) };
        // A browser picker also supplies the image file name, distinct from the material's name.
        params.insert("name".into(), json!(material));
        params.insert("role".into(), json!(role));
        app.run("material.setMap", Value::Object(params))
    });
}

fn exported(app: &mut VectorcraftApp, name: &str, builtin: bool, format: &str) {
    super::finish(app);
    let extension = if format == "mtlx" { "zip" } else { format };
    let filename = vectorcraft_engine::cmd::swatchlib::library_file_name(name, extension);
    let Some(mut result) = run(app, "material.export", json!({"name": name, "builtIn": builtin, "format": format})) else { return };
    let bytes = match crate::io::export::take_output(&mut result) {
        Ok(bytes) => bytes,
        Err(error) => {
            app.status(error);
            return;
        }
    };
    let filter = match extension {
        "glb" => FileFilter::new(tl!("Binary glTF"), &["glb"]),
        "gltf" => FileFilter::new(tl!("glTF"), &["gltf"]),
        _ => FileFilter::new(tl!("MaterialX and texture maps (ZIP)"), &["zip"]),
    };
    if let Err(error) = crate::io::save::write_named_as(app, None, &filename, vec![filter], bytes, |_, path| Ok(json!({"path": path})))
        && error != "cancelled"
    {
        app.status(error);
    }
}

fn display_color(surface: &SurfaceMaterial) -> Color32 {
    let [r, g, b, _] = surface.base_color.unwrap_or([0.5, 0.5, 0.5, 1.0]);
    let [r, g, b] = [r, g, b].map(|v| (vectorcraft_color::cms::lab::linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

struct MaterialPreview {
    bytes: Arc<Vec<u8>>,
    linear: bool,
    factor: [f32; 4],
}

impl ThumbSource<String> for MaterialPreview {
    fn revision_guard(&self, _: &String, _: &ThumbRequest) -> Option<Arc<dyn std::any::Any + Send + Sync>> {
        Some(Arc::new(Arc::downgrade(&self.bytes)))
    }

    fn revision(&self, key: &String, _: &ThumbRequest) -> Revision {
        Revision::of(&(key, Arc::as_ptr(&self.bytes) as usize, self.linear, self.factor.map(f32::to_bits)))
    }

    fn render(&self, _: &String, request: &ThumbRequest) -> ThumbRender {
        let (bytes, linear, factor, side) = (self.bytes.clone(), self.linear, self.factor, request.side);
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message("cancelled".into()));
            }
            let (image, icc) =
                vectorcraft_doc::decode::decode_within(&bytes, 256 << 20).map_err(|_| LoadFailure::Unreadable)?.ok_or(LoadFailure::Unreadable)?;
            let image = if linear { image } else { vectorcraft_doc::source_icc::in_srgb(image, icc.as_deref()) };
            let mut image = image.thumbnail(side, side).into_rgba8();
            for pixel in image.pixels_mut() {
                for (channel, factor) in pixel.0[..3].iter_mut().zip(factor) {
                    let raw = f32::from(*channel) / 255.0;
                    let value = if linear { raw } else { vectorcraft_color::cms::lab::srgb_to_linear(raw) };
                    *channel = (vectorcraft_color::cms::lab::linear_to_srgb(value * factor).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
                pixel.0[3] = (f32::from(pixel.0[3]) * factor[3]).round() as u8;
            }
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message("cancelled".into()));
            }
            Ok(LoadedPicture::Image(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], &image.into_raw())))
        }))
    }
}

fn paint_preview(cx: &craft::ui::primitives::ContentPainterCx<'_>, rect: egui::Rect, doc: &vectorcraft_doc::Document, preset: &MaterialPreset) {
    if let Some(map) = preset.surface.maps.get(&Role::BaseColor)
        && let Some(blob) = doc.images.get(&map.key)
    {
        let source = MaterialPreview { bytes: blob.bytes.clone(), linear: map.linear, factor: preset.surface.base_color.unwrap_or([1.0; 4]) };
        let ctx = cx.painter.ctx();
        let thumbs = Thumbnails::in_context(ctx, "vc-material-previews", ThumbnailOptions::new());
        let request = ThumbRequest::for_cell(rect.width().max(rect.height()), ctx.pixels_per_point());
        let state = thumbs.state(ctx, &source, &map.key, &request, Priority::VISIBLE);
        if thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false)) {
            return;
        }
    }
    cx.data_shapes([egui::Shape::rect_filled(rect, 4.0, display_color(&preset.surface))]);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn paint_source_preview(cx: &craft::ui::primitives::ContentPainterCx<'_>, rect: egui::Rect, id: &str, bytes: &Arc<Vec<u8>>) {
    let source = MaterialPreview { bytes: bytes.clone(), linear: false, factor: [1.0; 4] };
    let ctx = cx.painter.ctx();
    let thumbs = Thumbnails::in_context(ctx, "vc-ambientcg-previews", ThumbnailOptions::new());
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), ctx.pixels_per_point());
    let state = thumbs.state(ctx, &source, &id.to_owned(), &request, Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false));
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::BaseColor => tl!("Base Color"),
        Role::Roughness => tl!("Roughness"),
        Role::Metallic => tl!("Metallic"),
        Role::Normal => tl!("Normal"),
        Role::AmbientOcclusion => tl!("Ambient Occlusion"),
        Role::Height => tl!("Height"),
        Role::Opacity => tl!("Opacity"),
        Role::Emissive => tl!("Emission"),
    }
}

/// Sets the base color of the document material `preset` to `color`, keeping its opacity, as one undo step. A material
/// that uses the artwork's color takes `color` as its own; one that already shows `color` is left as it is.
pub(super) fn set_base_color(app: &mut VectorcraftApp, preset: &MaterialPreset, color: Srgba) -> Result<(), String> {
    let mut surface = preset.surface.clone();
    if let Some([r, g, b, _]) = surface.base_color {
        let shown = Srgba::from_rgb_array([r, g, b].map(vectorcraft_color::cms::lab::linear_to_srgb));
        if shown.to_hex() == color.with_alpha(1.0).to_hex() {
            return Ok(());
        }
    }
    let alpha = surface.base_color.map_or(1.0, |[_, _, _, alpha]| alpha);
    let [r, g, b] = [color.r, color.g, color.b].map(vectorcraft_color::cms::lab::srgb_to_linear);
    surface.base_color = Some([r, g, b, alpha]);
    app.run("material.set", json!({"name": preset.name, "surface": surface})).map(|_| ())
}

fn properties(app: &mut VectorcraftApp, ui: &mut Ui, preset: &MaterialPreset) {
    if let Some(source) = &preset.source {
        Text::new(format!("{} · {} · {}", source.provider, source.asset_id, source.licence)).shade(Shade::Faint).show(ui);
    }
    let scope = (app.three_d.library.drawing, &preset.name);
    let edited = TextField::new(tl!("Name"), Bind::given(preset.name.clone())).edit_target(scope).show(ui).events.committed().cloned();
    if let Some(name) = edited.filter(|n| n != &preset.name) {
        if run(app, "material.rename", json!({"name": preset.name, "newName": name})).is_some() {
            app.three_d.library.selected = Some((false, name));
        }
        return;
    }
    let s = &preset.surface;
    let params = [
        Param::new("baseColor", tl!("Base Color"), ParamKind::color(Some([1.0; 3]))),
        Param::new("opacity", tl!("Opacity"), ParamKind::range(0.0, 1.0, 1.0, SliderScale::Linear)).decimals(2),
        Param::new("roughness", tl!("Roughness"), ParamKind::range(0.0, 1.0, 1.0, SliderScale::Linear)).decimals(2),
        Param::new("metallic", tl!("Metallic"), ParamKind::range(0.0, 1.0, 0.0, SliderScale::Linear)).decimals(2),
        Param::new("repeatU", tl!("Tile Horizontally"), ParamKind::range(0.01, 100.0, 1.0, SliderScale::Linear)).decimals(2),
        Param::new("repeatV", tl!("Tile Vertically"), ParamKind::range(0.01, 100.0, 1.0, SliderScale::Linear)).decimals(2),
        Param::new("rotation", tl!("Rotation"), ParamKind::range(-360.0, 360.0, 0.0, SliderScale::Linear)).decimals(1),
        Param::new("offsetU", tl!("Horizontal Offset"), ParamKind::range(-100.0, 100.0, 0.0, SliderScale::Linear)).decimals(2),
        Param::new("offsetV", tl!("Vertical Offset"), ParamKind::range(-100.0, 100.0, 0.0, SliderScale::Linear)).decimals(2),
        Param::new("height", tl!("Height Strength"), ParamKind::range(0.0, 8.0, 1.0, SliderScale::Linear)).decimals(2),
    ];
    let mut fields = DialogFields::new();
    let [r, g, b, alpha] = s.base_color.unwrap_or([1.0; 4]);
    let display = [r, g, b].map(vectorcraft_color::cms::lab::linear_to_srgb);
    fields.set("baseColor", FieldValue::Color(display));
    fields.set("opacity", f64::from(alpha));
    fields.set("roughness", s.roughness);
    fields.set("metallic", s.metallic);
    fields.set("repeatU", f64::from(s.repeat[0]));
    fields.set("repeatV", f64::from(s.repeat[1]));
    fields.set("rotation", f64::from(s.rotation));
    fields.set("height", f64::from(s.height_scale));
    fields.set("offsetU", f64::from(s.offset[0]));
    fields.set("offsetV", f64::from(s.offset[1]));
    // The base color prints with the 3D art: over a CMYK document its row draws the nearest printable color.
    let cmyk = crate::panels::color::cmyk_document(app);
    let out = ui
        .push_id((scope, "material-properties"), |ui| {
            crate::panels::color::printed_rows(ParamRows::new(tl!("Material Properties"), &params, Bind::given(fields)), cmyk).show(ui)
        })
        .inner;
    if out.events.iter().any(|event| matches!(event, EditEvent::Set { .. } | EditEvent::Commit { .. }))
        && let Some(values) = out.values
    {
        let mut surface = s.clone();
        let edited_color = values.color("baseColor").unwrap_or(display);
        let edited_alpha = values.number("opacity").unwrap_or(f64::from(alpha)) as f32;
        if edited_color != display || edited_alpha != alpha {
            let [r, g, b] = edited_color.map(vectorcraft_color::cms::lab::srgb_to_linear);
            surface.base_color = Some([r, g, b, edited_alpha]);
        }
        surface.roughness = values.number("roughness").unwrap_or(s.roughness);
        surface.metallic = values.number("metallic").unwrap_or(s.metallic);
        surface.repeat[0] = values.number("repeatU").unwrap_or(f64::from(s.repeat[0])) as f32;
        surface.repeat[1] = values.number("repeatV").unwrap_or(f64::from(s.repeat[1])) as f32;
        surface.rotation = values.number("rotation").unwrap_or(f64::from(s.rotation)) as f32;
        surface.height_scale = values.number("height").unwrap_or(f64::from(s.height_scale)) as f32;
        surface.offset[0] = values.number("offsetU").unwrap_or(f64::from(s.offset[0])) as f32;
        surface.offset[1] = values.number("offsetV").unwrap_or(f64::from(s.offset[1])) as f32;
        if &surface != s {
            run(app, "material.set", json!({"name": preset.name, "surface": surface}));
        }
    }
    if let Some(request) = out.pick_color {
        super::finish(app);
        // The material as this pass's own edits left it.
        if let Some(opened) = app.session.active().and_then(|st| st.doc.material(&preset.name)).cloned() {
            crate::dialogs::color_picker::open_for_panel(app, request, super::ColorRow::Material(Box::new(opened)));
        }
    }
    if clicked(&Button::new(tl!("Use Artwork Color")).enabled(s.base_color.is_some()).show(ui)) {
        let mut surface = s.clone();
        surface.base_color = None;
        run(app, "material.set", json!({"name": preset.name, "surface": surface}));
    }
    if clicked(&Button::new(tl!("DirectX Normal")).selected(s.normal_y_down).enabled(s.maps.contains_key(&Role::Normal)).show(ui)) {
        let mut surface = s.clone();
        surface.normal_y_down = !surface.normal_y_down;
        run(app, "material.set", json!({"name": preset.name, "surface": surface}));
    }
    Text::new(tl!("Texture Maps")).show(ui);
    for role in [Role::BaseColor, Role::Roughness, Role::Metallic, Role::Normal, Role::AmbientOcclusion, Role::Height, Role::Opacity, Role::Emissive]
    {
        let present = s.maps.contains_key(&role);
        Row::new().show(ui, |ui, _| {
            Text::new(role_label(role)).show(ui);
            if clicked(
                &Button::new(if present { tl!("Replace…") } else { tl!("Add…") })
                    .id_salt(("map", role as u8))
                    .enabled(file_asks::can(app, PickKind::Open))
                    .show(ui),
            ) {
                replace_map(app, preset.name.clone(), role);
            }
            if clicked(&Button::new(tl!("Clear")).id_salt(("clear-map", role as u8)).enabled(present).show(ui)) {
                run(app, "material.setMap", json!({"name": preset.name, "role": role, "clear": true}));
            }
        });
    }
}

pub(super) fn refresh(app: &mut VectorcraftApp) {
    let entries = run(app, "material.library.list", json!({})).and_then(|v| v["materials"].as_array().cloned()).unwrap_or_default();
    app.three_d.library.installed = Some(entries.iter().filter_map(|e| Some((e["id"].as_str()?.into(), e["name"].as_str()?.into()))).collect());
}

pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else {
        return crate::panels::empty_state(ui, "dc-cube", tl!("No document"), tl!("Open a document to use its materials."));
    };
    let drawing = (st.uid, st.reverts);
    let doc = st.doc.clone();
    let selected = !st.selection.objects.is_empty();
    if app.three_d.library.drawing != Some(drawing) {
        app.three_d.library.selected = None;
        app.three_d.library.drawing = Some(drawing);
    }
    Text::new(tl!("Materials")).show(ui);
    let presets: Vec<_> = vectorcraft_engine::cmd::materials::builtins()
        .into_iter()
        .map(|m| (true, m))
        .chain(doc.materials.iter().cloned().map(|m| (false, m)))
        .collect();
    let source = keyed(&presets[..], |(built_in, preset): &(bool, MaterialPreset)| (*built_in, preset.name.clone()))
        .with_text(|(_, preset)| Cow::Borrowed(preset.name.as_str()));
    let mut selection = app.three_d.library.selected.clone().map_or_else(Selection::default, Selection::single);
    let grid = TileGrid::new(tl!("Materials")).select(SelectMode::Single).activate(ActivateOn::Click).max_rows(3);
    let _ = grid.selection(Bind::bound(&mut selection)).show_items(ui, &source, &mut |key, _| {
        let Some((_, preset)) = presets.iter().find(|(builtin, preset)| *builtin == key.0 && preset.name == key.1) else {
            return Tile::new(key.1.clone());
        };
        let (doc, preset) = (doc.clone(), preset.clone());
        Tile::new(key.1.clone()).thumb(ThumbAspect::new(1, 1), move |cx, bounds| paint_preview(cx, bounds, &doc, &preset))
    });
    app.three_d.library.selected = selection.lead;
    Row::new().show(ui, |ui, _| {
        let opener = Button::new(tl!("Import…")).enabled(file_asks::can(app, PickKind::Open)).show(ui);
        let entries =
            [Entry::new(false, tl!("Material File…")), Entry::new(true, tl!("Texture Folder…")).enabled(file_asks::can(app, PickKind::Folder))];
        if let Some(folder) = Menu::new(tl!("Import Material")).values().opened_by(&opener, Trigger::Press).pick(ui, &entries).picked {
            import(app, folder);
        }
        if clicked(&Button::new(tl!("New Material")).show(ui)) {
            let name = (1..=MaterialPreset::MAX + 1).map(|n| format!("{} {n}", tl!("Material"))).find(|name| doc.material(name).is_none());
            if let Some(name) = name {
                let surface = super::target(app).and_then(|target| target.params.get("material").cloned()).unwrap_or(json!({}));
                if run(app, "material.new", json!({"name": name, "surface": surface})).is_some() {
                    app.three_d.library.selected = Some((false, name));
                }
            }
        }
    });
    let current = app
        .three_d
        .library
        .selected
        .clone()
        .and_then(|key| presets.iter().find(|(builtin, material)| *builtin == key.0 && material.name == key.1).cloned());
    Row::new().show(ui, |ui, _| {
        if let Some((builtin, preset)) = &current
            && clicked(&Button::new(tl!("Apply")).enabled(selected).show(ui))
        {
            super::finish(app);
            run(app, "material.apply", json!({"name": &preset.name, "builtIn": builtin}));
        }
        let can_clear = app.session.active().is_some_and(|st| st.selection.objects.iter().any(|id| st.doc.node(*id).and_then(super::find).is_some()));
        if clicked(&Button::new(tl!("Clear Material")).enabled(can_clear).show(ui)) {
            super::finish(app);
            run(app, "material.clear", json!({}));
        }
        if let Some((builtin, preset)) = &current
            && clicked(&Button::new(tl!("Delete")).enabled(!*builtin).show(ui))
        {
            run(app, "material.delete", json!({"name": &preset.name}));
            app.three_d.library.selected = None;
        }
    });
    if let Some((builtin, preset)) = current {
        let name = &preset.name;
        if !builtin {
            properties(app, ui, &preset);
        }
        let opener = Button::new(tl!("Export…")).enabled(file_asks::can(app, PickKind::Save)).show(ui);
        let entries =
            [Entry::new("mtlx", tl!("MaterialX and Textures (ZIP)")), Entry::new("gltf", tl!("glTF")), Entry::new("glb", tl!("Binary glTF"))];
        if let Some(format) = Menu::new(tl!("Export Material")).values().opened_by(&opener, Trigger::Press).pick(ui, &entries).picked {
            exported(app, name, builtin, format);
        }
        if clicked(&Button::new(tl!("Add to Library")).enabled(app.session.material_library_dir.is_some()).show(ui))
            && run(app, "material.library.save", json!({"name": name, "builtIn": builtin})).is_some()
        {
            refresh(app);
        }
    }
    if app.session.material_library_dir.is_some() {
        Text::new(tl!("User Library")).show(ui);
        if app.three_d.library.installed.is_none() || clicked(&Button::new(tl!("Refresh")).show(ui)) {
            refresh(app);
        }
        let installed = app.three_d.library.installed.clone().unwrap_or_default();
        for (id, label) in installed {
            if clicked(&Button::new(label).selected(app.three_d.library.selected_installed.as_ref() == Some(&id)).id_salt(&id).show(ui)) {
                app.three_d.library.selected_installed = Some(id);
            }
        }
        if let Some(id) = app.three_d.library.selected_installed.clone() {
            Row::new().show(ui, |ui, _| {
                if clicked(&Button::new(tl!("Add to Document")).show(ui))
                    && let Some(result) = run(app, "material.library.load", json!({"id": id}))
                {
                    app.three_d.library.selected = result["name"].as_str().map(|name| (false, name.into()));
                }
                if clicked(&Button::new(tl!("Remove from Library")).show(ui)) {
                    let id = id.clone();
                    crate::dialogs::confirm::ask_then(
                        app,
                        tl!("Remove this material from your library?"),
                        "",
                        Box::new(move |app| {
                            let result = app.run("material.library.remove", json!({"id": id}))?;
                            app.three_d.library.selected_installed = None;
                            refresh(app);
                            Ok(result)
                        }),
                    );
                }
            });
        }
    } else {
        Text::new(tl!("The local Materials library is unavailable here.")).shade(Shade::Faint).show(ui);
    }
    #[cfg(not(target_arch = "wasm32"))]
    super::material_source::show(app, ui);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::Services;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    #[test]
    fn a_narrow_material_dock_scrolls_to_its_library_controls() {
        let dir = vectorcraft_testkit::TempDir::new("narrow-material-dock");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.session.material_library_dir = Some(dir.to_string_lossy().into_owned());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.rotate", "params": {"rotationX": 0, "rotationY": 0, "rotationZ": 0}})).unwrap();
        app.three_d.page = "materials".into();
        let mut panel = Panel::new(app, |app, ui| crate::dock::panel_body(app, ui, crate::panels::three_d::ID));
        let dock_height = 200.0;
        panel.room(egui::vec2(250.0, dock_height));
        panel.frame();
        panel.frame();
        let visible = |panel: &Panel, name: &str| {
            if !panel.shows(name) {
                return false;
            }
            let rect = panel.rect(name);
            rect.top() >= 0.0 && rect.bottom() <= dock_height && panel.in_view(name)
        };
        assert!(!visible(&panel, "Import…"), "the narrow dock needs scrolling to reach the import row");
        for _ in 0..60 {
            panel.scroll_at(egui::pos2(225.0, 100.0), -45.0);
            for _ in 0..4 {
                panel.frame();
            }
            if visible(&panel, "Import…") && visible(&panel, "New Material") {
                break;
            }
        }
        assert!(visible(&panel, "Import…"), "the material import row must be reachable by scrolling the dock body");
        assert!(visible(&panel, "New Material"), "the material creation button must be fully visible too");
        panel.click("New Material");
        assert!(panel.app().session.doc().unwrap().doc.material("Material 1").is_some());
    }

    #[test]
    fn material_panel_applies_and_restores_a_saved_library_entry() {
        let dir = vectorcraft_testkit::TempDir::new("material-panel-library");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.session.material_library_dir = Some(dir.to_string_lossy().into_owned());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(400.0, 2400.0));
        panel.click("New Material");
        let material = panel.app().run("material.get", json!({"name": "Material 1"})).unwrap();
        panel.click("Apply");
        let applied = panel.app().run("effect.list", json!({})).unwrap()["applied"].clone();
        assert_eq!(applied[0]["effects"][0]["params"]["material"], material["surface"]);
        panel.click("Add to Library");
        let installed = panel.app().run("material.library.list", json!({})).unwrap();
        assert_eq!(installed["materials"].as_array().unwrap().len(), 1);
        panel.click("Delete");
        assert!(panel.app().session.doc().unwrap().doc.materials.is_empty());
        assert_eq!(panel.app().run("effect.list", json!({})).unwrap()["applied"], applied);
        assert!(panel.shows("Clear Material"), "deleting the preset must leave the applied surface clearable");
        assert!(panel.enabled("Clear Material"));
        panel.click("Clear Material");
        let cleared = panel.app().run("effect.list", json!({})).unwrap();
        assert_eq!(cleared["applied"][0]["effects"][0]["params"]["material"], json!({"roughness": 1.0, "metallic": 0.0}));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().run("effect.list", json!({})).unwrap()["applied"], applied);
        panel.frame();
        panel.click("Material 1");
        panel.click("Add to Document");
        let restored = panel.app().run("material.get", json!({"name": "Material 1"})).unwrap();
        assert_eq!(restored["surface"], material["surface"]);
        panel.click("Clear Material");
        let cleared = panel.app().run("effect.list", json!({})).unwrap();
        assert_eq!(cleared["applied"][0]["effects"][0]["params"]["material"], json!({"roughness": 1.0, "metallic": 0.0}));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().run("effect.list", json!({})).unwrap()["applied"], applied);
    }

    #[test]
    fn clear_material_accepts_a_selection_starting_with_a_plain_shape() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        let plain = app.run("shape.rectangle", json!({"x":10,"y":10,"width":20,"height":20})).unwrap()["id"].clone();
        let solid = app.run("shape.rectangle", json!({"x":40,"y":40,"width":40,"height":40})).unwrap()["id"].clone();
        app.run("material.new", json!({"name":"Paint","surface":{"roughness":0.5,"metallic":0.2}})).unwrap();
        app.run("material.apply", json!({"name":"Paint","ids":[solid]})).unwrap();
        app.run("select.set", json!({"ids":[plain,solid]})).unwrap();
        assert!(super::super::target(&app).is_none(), "plain shape starts the selection");
        select_imported(&mut app, "Paint");
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(400.0, 2400.0));
        assert!(panel.enabled("Clear Material"));
        panel.click("Clear Material");
        let app = panel.app();
        let doc = &app.session.doc().unwrap().doc;
        assert!(doc.node(vectorcraft_doc::NodeId(plain.as_u64().unwrap())).unwrap().appearance.effects.is_empty());
        let effect = &doc.node(vectorcraft_doc::NodeId(solid.as_u64().unwrap())).unwrap().appearance.effects[0];
        assert_eq!(effect.params["material"], json!({"roughness":1.0,"metallic":0.0}));
    }
}
