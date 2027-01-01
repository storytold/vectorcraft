//! The plug-in manifest (`vc_manifest`) and parameter schema: what each parameter holds
//! ([`ParamSpec`]) and how dialogs show it ([`ParamUi`], in [`crate::dialog`]).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::dialog::ParamUi;
use crate::events::{EVENTS_API, Event};
use crate::permissions::{
    self, API_LEVEL, APPEARANCE_API, CONTEXT_API, DELETE_INPUTS_API, FILES_API, HOVER_API, IMPORT_PARTS_API, INPUTS_API, OUTPUT_KINDS_API,
    PANEL_INPUTS_API, PROGRESS_API, Permission, SCOPE_API, TOOL_API, TOOL_ICON_API, WRITES_API,
};
use crate::picked::MAX_FILES;
use crate::translations::Translations;
use crate::{Error, Result};

/// Longest manifest the host reads.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// The name of the custom section a module may carry its manifest in, so the host reads it
/// without running any of the module's code.
pub const MANIFEST_SECTION: &str = "vc_manifest";
/// Most parameters a plug-in may declare.
pub const MAX_PARAMS: usize = 256;
/// Most parameters outside groups (`group`): a dialog of more is sorted into sections.
pub const MAX_UNGROUPED: usize = 64;
/// Longest text a `string` parameter may hold, in characters.
pub const MAX_TEXT: usize = 4_096;
/// Most numbers a `numberList` parameter may hold.
pub const MAX_LIST: usize = 256;
/// Most file extensions an exporter or an importer may declare.
pub const MAX_EXTENSIONS: usize = 8;
/// Most menu commands a plug-in may add (`commands`).
pub const MAX_COMMANDS: usize = 32;
/// Longest command id, in characters.
pub const MAX_COMMAND_ID: usize = 32;

/// Most commands a manifest's `commandAllowlist` names.
pub const MAX_ALLOWED_COMMANDS: usize = 256;

/// Longest command id a manifest's `commandAllowlist` names, in bytes.
pub const MAX_ALLOWED_ID: usize = 128;

/// The menus a command's `menu` may name, each as its path of English menu labels. File, Window,
/// Help and the application menu are not among them, and neither are the submenus that list
/// files, fonts, panels or other plug-ins.
pub const MENU_PLACES: &[&[&str]] = &[
    &["Edit"],
    &["Edit", "Edit Colors"],
    &["Object"],
    &["Object", "Transform"],
    &["Object", "Arrange"],
    &["Object", "Path"],
    &["Object", "Compound Path"],
    &["Object", "Clipping Mask"],
    &["Type"],
    &["Select"],
    &["Select", "Same"],
    &["Select", "Object"],
    &["Effect"],
    &["View"],
];

/// Most commands of one plug-in that one context menu lists (`menu.context`).
pub const MAX_CONTEXT_COMMANDS: usize = 8;

/// Where a command's `menu` places it: in the menu at `path` (one of [`MENU_PLACES`]), after the
/// built-in item labeled `after` (1 to 64 printable characters), or at the end of that menu when
/// `after` is left out or names no built-in item there.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MenuPlace {
    pub path: &'static [&'static str],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// A context menu a command's `menu.context` lists it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextMenu {
    /// The canvas context menu, while objects are selected.
    Canvas,
    /// The menu of a layer, group or object row of the Layers panel.
    Layers,
}

impl ContextMenu {
    /// Its name in a manifest.
    pub fn name(self) -> &'static str {
        match self {
            ContextMenu::Canvas => "canvas",
            ContextMenu::Layers => "layers",
        }
    }
}

/// When a context menu item can be chosen (`when`); without one it always can.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextWhen {
    /// One or more objects are selected (in the Layers panel: one or more rows are clicked).
    Selection,
    /// Exactly one object, which is not a layer, is selected or clicked.
    OneObject,
    /// One of the objects selected or clicked is a type object.
    TypeObject,
    /// Every row clicked in the Layers panel is a layer or sublayer (Layers panel only).
    LayerRow,
}

impl ContextWhen {
    const ALL: [(&'static str, ContextWhen); 4] = [
        ("selection", ContextWhen::Selection),
        ("oneObject", ContextWhen::OneObject),
        ("typeObject", ContextWhen::TypeObject),
        ("layerRow", ContextWhen::LayerRow),
    ];

    /// The conditions context menu `menu` takes: every one in the Layers panel, all but
    /// `layerRow` on the canvas.
    fn allowed(menu: ContextMenu) -> impl Iterator<Item = (&'static str, ContextWhen)> {
        Self::ALL.into_iter().filter(move |(_, w)| menu == ContextMenu::Layers || *w != ContextWhen::LayerRow)
    }
}

/// One entry of a command's `menu.context`: the context menu that lists it and when its item can
/// be chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ContextPlace {
    pub menu: ContextMenu,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<ContextWhen>,
}

impl ContextPlace {
    /// Reads `menu.context`: a list of `{"menu": "canvas" | "layers", "when"?: condition}`, each
    /// menu at most once.
    fn read_list(v: &Value) -> std::result::Result<Vec<ContextPlace>, String> {
        let Some(list) = v.as_array() else {
            let key = "menu.context";
            return Err(format!("`{key}` must be a list"));
        };
        let mut out: Vec<ContextPlace> = Vec::with_capacity(list.len().min(2));
        for (i, entry) in list.iter().enumerate() {
            let Some(o) = entry.as_object() else {
                let key = format!("menu.context[{i}]");
                return Err(format!("`{key}` must be an object"));
            };
            if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "menu" | "when")) {
                let k = crate::permissions::display_text(k, crate::permissions::MAX_SHOWN_FIELD);
                return Err(format!("unknown key `{k}`; the keys here are {}", "menu, when"));
            }
            let menu = match o.get("menu").and_then(Value::as_str) {
                Some("canvas") => ContextMenu::Canvas,
                Some("layers") => ContextMenu::Layers,
                _ => {
                    let k = format!("menu.context[{i}].menu");
                    return Err(format!("`{k}` must be one of {}", "\"canvas\", \"layers\""));
                }
            };
            let when = match o.get("when") {
                None => None,
                Some(w) => {
                    let found = w.as_str().and_then(|w| ContextWhen::allowed(menu).find(|(name, _)| *name == w));
                    match found {
                        Some((_, when)) => Some(when),
                        None => {
                            let k = format!("menu.context[{i}].when");
                            let names: Vec<String> = ContextWhen::allowed(menu).map(|(name, _)| format!("{name:?}")).collect();
                            return Err(format!("`{k}` must be one of {}", names.join(", ")));
                        }
                    }
                }
            };
            if out.iter().any(|p| p.menu == menu) {
                let (key, name) = ("menu.context", menu.name());
                return Err(format!("`{key}` names \"{name}\" twice"));
            }
            out.push(ContextPlace { menu, when });
        }
        Ok(out)
    }
}

impl MenuPlace {
    /// Reads a command's `menu` value: `{"path"?: [label, …], "after"?: label, "context"?: [...]}`
    /// ([`ContextPlace::read_list`]). `path` may be left out only when `context` is given, and
    /// `after` only goes with `path`.
    fn read(v: &Value) -> std::result::Result<(Option<MenuPlace>, Vec<ContextPlace>), String> {
        let wrong_path = || {
            let k = "menu.path";
            let places: Vec<String> =
                MENU_PLACES.iter().map(|p| format!("[{}]", p.iter().map(|l| format!("{l:?}")).collect::<Vec<_>>().join(", "))).collect();
            format!("`{k}` must be one of {}", places.join(", "))
        };
        let Some(o) = v.as_object() else {
            let key = "menu";
            return Err(format!("`{key}` must be an object"));
        };
        if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "path" | "after" | "context")) {
            let k = crate::permissions::display_text(k, crate::permissions::MAX_SHOWN_FIELD);
            return Err(format!("unknown key `{k}`; the keys here are {}", "path, after, context"));
        }
        let context = match o.get("context") {
            Some(c) => ContextPlace::read_list(c)?,
            None => Vec::new(),
        };
        if o.get("context").is_some() && !o.contains_key("path") && !o.contains_key("after") {
            return Ok((None, context));
        }
        let path: Vec<&str> = match o.get("path").and_then(Value::as_array) {
            Some(path) => path.iter().map(Value::as_str).collect::<Option<_>>().ok_or_else(wrong_path)?,
            None => return Err(wrong_path()),
        };
        let path = *MENU_PLACES.iter().find(|p| **p == path.as_slice()).ok_or_else(wrong_path)?;
        let key = "menu.after";
        let after = match o.get("after") {
            None => None,
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                if trimmed.is_empty() || s.chars().count() > 64 || s.chars().any(char::is_control) {
                    return Err(format!("`{key}` must be 1-64 printable characters"));
                }
                Some(trimmed.to_string())
            }
            Some(_) => return Err(format!("`{key}` must be a string")),
        };
        Ok((Some(MenuPlace { path, after }), context))
    }
}

/// What a plug-in is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// An object filter: reads the selected paths and returns the objects to keep, change or add
    /// (Object › Plug-ins, `plugin.run`).
    Filter,
    /// A live effect: rewrites one object's geometry each time it is drawn, from its appearance
    /// stack (Effect › Plug-ins, `effect.apply`).
    Effect,
    /// An exporter: writes the document in a file format of its own, whose extensions the manifest
    /// lists (File › Export › Export As, `document.export`; see [`crate::export`]).
    Exporter,
    /// An importer: reads a file in a format of its own, whose extensions the manifest lists, into
    /// a new document (File › Open, `document.open`; see [`crate::import`]).
    Importer,
    /// A generator: draws art from its parameters alone into a generated art object, which keeps
    /// them so the art can be drawn again with changed ones (Object › Plug-ins, `plugin.generate`;
    /// see [`crate::generate`]).
    Generator,
    /// A panel: a panel of its own whose contents it declares, answering the events of its fields
    /// with new contents and commands to run (`plugin.panelEvent`; see [`crate::panel`]).
    Panel,
    /// A tool: a tool of its own in the toolbar, which answers the presses and drags made with it on
    /// the canvas with guides and with new or changed paths (see [`crate::tool`]).
    Tool,
}

/// An event a panel asks for in its manifest (`panelEvents`), besides those of its own fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelEvent {
    /// The selection changed: another document came to the front, or other objects, or other
    /// anchors or segments of them, were selected ([`crate::panel::Event::Selection`]).
    Selection,
    /// The active document or its persistent content changed.
    Document,
    /// The application interface theme changed.
    Theme,
}

impl Kind {
    /// Every kind, in the order the docs list them.
    pub const ALL: [Kind; 7] = [Kind::Filter, Kind::Effect, Kind::Exporter, Kind::Importer, Kind::Generator, Kind::Panel, Kind::Tool];

    /// Its name in a manifest's `kind`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Filter => "filter",
            Kind::Effect => "effect",
            Kind::Exporter => "exporter",
            Kind::Importer => "importer",
            Kind::Generator => "generator",
            Kind::Panel => "panel",
            Kind::Tool => "tool",
        }
    }
}

/// A kind of object a filter or a panel may ask to be given besides paths and compound paths (its
/// manifest's `inputs`, plug-in API level 2, or 11 for a panel). A filter reads these objects and
/// returns each one as it was given: it can't change or delete them
/// ([`crate::objects::decode_output_with`]). A panel only reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputKind {
    /// Point, area and path type: its text runs with their character attributes, and its
    /// paragraph attributes.
    Type,
    /// An embedded or linked image: its size, color mode and, when small, its pixels.
    Image,
    /// A symbol instance: the symbol it shows and its transform.
    SymbolInstance,
}

impl InputKind {
    /// Every kind, in the order the docs list them.
    pub const ALL: [InputKind; 3] = [InputKind::Type, InputKind::Image, InputKind::SymbolInstance];

    /// Its name in `inputs`, which is also the `type` of such an object in a filter's input.
    pub fn name(self) -> &'static str {
        match self {
            InputKind::Type => "type",
            InputKind::Image => "image",
            InputKind::SymbolInstance => "symbolInstance",
        }
    }

    /// The kind named `name`.
    pub fn parse(name: &str) -> Option<InputKind> {
        InputKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// Where a filter run takes its objects from. A manifest or command's `inputScope` can read
/// beyond the selection only at [`SCOPE_API`] with an explicit `doc.read` permission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputScope {
    /// The selected objects, including eligible objects inside selected groups and layers.
    #[default]
    Selection,
    /// The active layer's eligible objects, including its groups and sublayers.
    ActiveLayer,
    /// Every layer's eligible objects, within the current isolation when one is active.
    Document,
}

impl InputScope {
    /// Every scope in documentation order.
    pub const ALL: [InputScope; 3] = [InputScope::Selection, InputScope::ActiveLayer, InputScope::Document];

    /// Its manifest name.
    pub fn name(self) -> &'static str {
        match self {
            InputScope::Selection => "selection",
            InputScope::ActiveLayer => "activeLayer",
            InputScope::Document => "document",
        }
    }

    /// The scope named `name`.
    pub fn parse(name: &str) -> Option<InputScope> {
        Self::ALL.into_iter().find(|scope| scope.name() == name)
    }

    /// Whether it is the default selection scope.
    pub fn is_selection(&self) -> bool {
        *self == InputScope::Selection
    }

    /// The error when this source exceeds the input's share of the memory budget.
    pub fn too_large(self) -> &'static str {
        match self {
            InputScope::Selection => crate::runtime::SELECTION_TOO_LARGE,
            InputScope::ActiveLayer => "memory budget (the layer is too large to hand over)",
            InputScope::Document => "memory budget (the document is too large to hand over)",
        }
    }
}

/// A kind of content an importer may return besides paths and compound paths (its manifest's
/// `outputKinds`, plug-in API level 4). Output holding a kind its manifest doesn't list is refused
/// ([`crate::import::decode_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputKind {
    /// Point type: its text, font family and style, size and fill.
    Type,
    /// An embedded image: its size in pixels and its RGBA pixels.
    Image,
    /// Top-level layers: their names, whether they show and are locked, and the objects each holds.
    Layer,
    /// Artboards: their names and rectangles.
    Artboard,
}

impl OutputKind {
    /// Every kind, in the order the docs list them.
    pub const ALL: [OutputKind; 4] = [OutputKind::Type, OutputKind::Image, OutputKind::Layer, OutputKind::Artboard];

    /// Its name in `outputKinds`. A type or an image object's `type` in the output is this name too.
    pub fn name(self) -> &'static str {
        match self {
            OutputKind::Type => "type",
            OutputKind::Image => "image",
            OutputKind::Layer => "layer",
            OutputKind::Artboard => "artboard",
        }
    }

    /// The kind named `name`.
    pub fn parse(name: &str) -> Option<OutputKind> {
        OutputKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// A part of the active document a filter or a plug-in command asks to be given in
/// `_context.document`, with or without a selection (its manifest's `context`, plug-in API level 3):
/// plain values to read, never objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextSection {
    /// The document's name (never its path), color mode, units, the active artboard's size, the
    /// bleed and the raster effects resolution.
    Settings,
    /// Every artboard's id, name and rectangle, and which one is active.
    Artboards,
    /// Every layer and sublayer: name, visibility, lock, nesting, and which one is current.
    Layers,
    /// Every swatch, as `swatch.list` lists it.
    Swatches,
}

impl ContextSection {
    /// Every section, in the order the docs list them.
    pub const ALL: [ContextSection; 4] = [ContextSection::Settings, ContextSection::Artboards, ContextSection::Layers, ContextSection::Swatches];

    /// Its name in `context`, which is also its key in `_context.document`.
    pub fn name(self) -> &'static str {
        match self {
            ContextSection::Settings => "settings",
            ContextSection::Artboards => "artboards",
            ContextSection::Layers => "layers",
            ContextSection::Swatches => "swatches",
        }
    }

    /// The section named `name`.
    pub fn parse(name: &str) -> Option<ContextSection> {
        ContextSection::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// The error of a `context` that is not a list of distinct section names.
const CONTEXT_LIST: &str = "`context` must list distinct sections: settings, artboards, layers or swatches";

/// How much one run of a plug-in may compute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Budget {
    /// The usual budget ([`crate::Limits::default`]).
    #[default]
    Light,
    /// A filter's larger budget for heavy but legitimate work (routing, packing, simulation):
    /// [`crate::HEAVY_FUEL`] instructions and [`crate::HEAVY_WALL_TIME_MS`]; an exporter's for a
    /// machine file that takes far more work than drawing the document:
    /// [`crate::export::HEAVY_FUEL`] instructions per export. The user allows it once, when the
    /// plug-in is installed. The app runs a heavy filter in the background with Cancel, and a heavy
    /// exporter where the export runs.
    Heavy,
}

impl Budget {
    /// The usual budget, which a manifest written back leaves out (`skip_serializing_if`).
    fn is_light(&self) -> bool {
        *self == Budget::Light
    }
}

/// What runs a plug-in's code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Runtime {
    /// A WebAssembly module ([`crate::Plugin::load`]); the manifest is the module's `vc_manifest`.
    #[default]
    Wasm,
    /// A JavaScript file run on `vectorcraft-js` ([`crate::js`]): an object filter whose manifest
    /// gives `"runtime": "js"`.
    Js,
}

impl Runtime {
    pub fn name(self) -> &'static str {
        match self {
            Runtime::Wasm => "wasm",
            Runtime::Js => "js",
        }
    }

    /// WebAssembly, which a manifest written back leaves out (`skip_serializing_if`).
    fn is_wasm(&self) -> bool {
        *self == Runtime::Wasm
    }
}

/// One declared parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ParamSpec {
    /// A real number in `min..=max`.
    Number { min: f64, max: f64, default: f64 },
    /// A whole number in `min..=max`.
    Int {
        #[serde(default = "int_min")]
        min: i64,
        #[serde(default = "int_max")]
        max: i64,
        #[serde(default)]
        default: i64,
    },
    /// A checkbox.
    Bool {
        #[serde(default)]
        default: bool,
    },
    /// One of `options` (a dropdown).
    Choice {
        options: Vec<String>,
        #[serde(default)]
        default: Option<String>,
    },
    /// Text of at most `max_length` characters (a text field).
    #[serde(rename = "string")]
    Text {
        #[serde(default)]
        default: String,
        #[serde(default = "text_max", rename = "maxLength")]
        max_length: usize,
    },
    /// `min_items` to `max_items` numbers, each in `min..=max` (a field of numbers separated by
    /// commas or spaces).
    #[serde(rename_all = "camelCase")]
    NumberList {
        min: f64,
        max: f64,
        #[serde(default)]
        default: Vec<f64>,
        #[serde(default)]
        min_items: usize,
        #[serde(default = "list_max")]
        max_items: usize,
    },
    /// A color (a color button that opens a color picker). Its default, and a value passed to
    /// `plugin.run`, is a color object as paints hold one (`{"model": "rgb", "r", "g", "b"}`, or
    /// `cmyk`, `gray`, `lab`) or a hex string (`"#3a7bd5"`); the plug-in always gets a color object.
    Color {
        /// As the manifest gives it (`null`: black), read with [`color_value`] when used, so a hex
        /// default follows the working RGB space in use then, not the one at install.
        #[serde(default)]
        default: Value,
    },
    /// Files a person picks for the run in its dialog, which the plug-in reads with the host import
    /// `vc_file_read` ([`crate::picked`]). The plug-in is given a list of `{"handle", "name", "size"}`,
    /// empty when no file was picked. A file is never given as a parameter: any value but an empty
    /// list is an error. Only a filter's parameters and a command's may be files, at `api`
    /// [`FILES_API`] with the permission `files.read`.
    #[serde(rename_all = "camelCase")]
    File {
        /// The file extensions the dialog offers, lower case and without the dot; none: any file.
        #[serde(default)]
        extensions: Vec<String>,
        /// Most files it holds, 1 to [`crate::picked::MAX_FILES`] (1 when left out).
        #[serde(default = "one_file")]
        max_files: usize,
    },
}

/// A color parameter's value: a color object, or a hex string (display sRGB, converted into the
/// active working RGB space as the color picker's choices are), its components clamped into range.
/// The alpha part of a hex string is left out.
pub fn color_value(v: &Value) -> Option<vectorcraft_color::Color> {
    use vectorcraft_color::{Color, cms};
    let c = match v {
        // test-lint: allow hex-alpha installed manifests, stored effects and recorded steps can hold one
        Value::String(s) => match Color::from_hex(s)? {
            Color::Rgb { r, g, b } => {
                let [r, g, b] = cms::active().srgb_to_rgb([r, g, b]);
                Color::rgb(r, g, b)
            }
            other => other,
        },
        Value::Object(_) => serde_json::from_value(v.clone()).ok()?,
        _ => return None,
    };
    Some(crate::objects::clamp_color(c))
}

fn int_min() -> i64 {
    -1_000_000
}
fn int_max() -> i64 {
    1_000_000
}
fn text_max() -> usize {
    256
}
fn list_max() -> usize {
    16
}
fn one_file() -> usize {
    1
}

/// Checks a list of file extensions: each 1 to 16 lower-case letters and digits, and none twice.
fn check_extensions(exts: &[String]) -> std::result::Result<(), String> {
    for (i, e) in exts.iter().enumerate() {
        if !(1..=16).contains(&e.len()) || !e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
            return Err(format!("extension {e:?}: use 1-16 lower-case letters and digits, without the dot"));
        }
        if exts.get(..i).is_some_and(|before| before.contains(e)) {
            return Err(format!("extension {e:?} is listed twice"));
        }
    }
    Ok(())
}
fn first_api() -> u32 {
    1
}
fn is_first_api(api: &u32) -> bool {
    *api == 1
}

/// One declared parameter: what it holds, and how dialogs show it. In the manifest both are keys of
/// the same object: `{"type": "number", "min": 0, "max": 10, "default": 1, "unit": "mm"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    #[serde(flatten)]
    pub spec: ParamSpec,
    #[serde(flatten)]
    pub ui: ParamUi,
}

/// A menu command a plug-in adds (`commands`): the host lists it under Object › Plug-ins › the
/// plug-in's name (Effect › Plug-ins for a live effect's), or in the menu its `menu` names, runs it
/// as the command `plugin.<plug-in id>.<id>`, and calls the plug-in's `vc_run` with
/// `_context.command` set to `id` and the parameters it declares.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Command {
    /// `[a-z][a-z0-9_]*`, at most [`MAX_COMMAND_ID`] characters, unique within the manifest.
    pub id: String,
    /// The menu label: 1 to 64 printable characters, shown with bidirectional characters escaped
    /// ([`crate::permissions::display_text`]).
    pub label: String,
    /// Parameters in declaration (dialog) order, declared as the manifest's own are.
    #[serde(default, deserialize_with = "ordered_params", serialize_with = "params_as_object")]
    pub params: Vec<(String, Param)>,
    /// Overrides the filter's input scope. An omitted value inherits the manifest's scope;
    /// an explicit `selection` restricts even a manifest that declares a broader scope.
    #[serde(default, rename = "inputScope")]
    pub input_scope: Option<InputScope>,
    /// The menu it is listed in instead of the plug-in's submenu (`menu`, read at
    /// [`crate::permissions::MENU_API`] and later).
    #[serde(skip)]
    pub place: Option<MenuPlace>,
    /// The context menus that also list it (`menu.context`, read at
    /// [`crate::permissions::MENU_API`] and later), at most one entry per menu.
    #[serde(skip)]
    pub context: Vec<ContextPlace>,
    /// Each `menu` value the manifest gives, until [`Manifest::parse`] reads them.
    #[serde(skip)]
    pub(crate) declared_menu: Vec<Value>,
}

/// A command as its manifest gives it: `id`, `label`, `params` and, when it has a place or context
/// menus, `menu` with its `path`, `after` and `context`.
impl Serialize for Command {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        fn params<S: serde::Serializer>(p: &&[(String, Param)], s: S) -> std::result::Result<S::Ok, S::Error> {
            params_as_object(p, s)
        }
        #[derive(Serialize)]
        struct Menu<'a> {
            #[serde(flatten)]
            place: Option<&'a MenuPlace>,
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            context: &'a [ContextPlace],
        }
        #[derive(Serialize)]
        struct Shown<'a> {
            id: &'a str,
            label: &'a str,
            #[serde(serialize_with = "params")]
            params: &'a [(String, Param)],
            #[serde(rename = "inputScope", skip_serializing_if = "Option::is_none")]
            input_scope: Option<InputScope>,
            #[serde(skip_serializing_if = "Option::is_none")]
            menu: Option<Menu<'a>>,
        }
        let menu = (self.place.is_some() || !self.context.is_empty()).then_some(Menu { place: self.place.as_ref(), context: &self.context });
        Shown { id: &self.id, label: &self.label, params: &self.params, input_scope: self.input_scope, menu }.serialize(s)
    }
}

impl Command {
    /// The label as menus and errors show it: control and bidirectional characters escaped, at
    /// most [`crate::permissions::MAX_SHOWN_NAME`] characters.
    pub fn shown_label(&self) -> String {
        crate::permissions::display_text(self.label.trim(), crate::permissions::MAX_SHOWN_NAME)
    }

    /// The label its menu item shows for plug-in `plugin_name`: [`Command::shown_label`], and for a
    /// command placed in another menu, followed by the plug-in's name in parentheses.
    pub fn menu_label(&self, plugin_name: &str) -> String {
        match self.place {
            None => self.shown_label(),
            Some(_) => {
                let name = crate::permissions::display_text(plugin_name.trim(), crate::permissions::MAX_SHOWN_NAME);
                format!("{} ({name})", self.shown_label())
            }
        }
    }
}

impl From<ParamSpec> for Param {
    fn from(spec: ParamSpec) -> Self {
        Param { spec, ui: ParamUi::default() }
    }
}

impl ParamSpec {
    /// The value a parameter takes when it isn't given (numeric defaults clamped into range).
    pub fn default_value(&self) -> Value {
        match self {
            ParamSpec::Number { min, max, default } => json!(default.clamp(*min, *max)),
            ParamSpec::Int { min, max, default } => json!((*default).clamp(*min, *max)),
            ParamSpec::Bool { default } => json!(default),
            ParamSpec::Choice { options, default } => json!(default.clone().or_else(|| options.first().cloned()).unwrap_or_default()),
            ParamSpec::Text { default, max_length } => json!(default.chars().take(*max_length).collect::<String>()),
            ParamSpec::NumberList { min, max, default, .. } => json!(default.iter().map(|x| x.clamp(*min, *max)).collect::<Vec<f64>>()),
            ParamSpec::Color { default } => serde_json::to_value(color_value(default).unwrap_or_default()).unwrap_or_default(),
            ParamSpec::File { .. } => json!([]),
        }
    }

    /// Most files the parameter holds: 0 unless it is a [`ParamSpec::File`].
    fn max_files(&self) -> usize {
        match self {
            ParamSpec::File { max_files, .. } => *max_files,
            _ => 0,
        }
    }

    /// Checks the spec of parameter `k`.
    fn validate(&self, k: &str) -> Result<()> {
        let bad = |what: &str| Err(Error::Manifest(format!("parameter `{k}`: {what}")));
        match self {
            ParamSpec::Number { min, max, default } if !(min.is_finite() && max.is_finite() && default.is_finite()) || min > max => bad("bad range"),
            ParamSpec::Int { min, max, .. } if min > max => bad("bad range"),
            ParamSpec::Choice { options, default } => {
                if options.is_empty() || options.len() > 64 || options.iter().any(|o| o.is_empty() || o.len() > 64 || o.chars().any(char::is_control))
                {
                    return bad("choices must be 1-64 non-empty, printable strings");
                }
                if default.as_ref().is_some_and(|d| !options.contains(d)) {
                    return bad("default is not one of the options");
                }
                Ok(())
            }
            ParamSpec::Color { default } if !default.is_null() && color_value(default).is_none() => {
                bad("a color default must be a color object or a hex string such as \"#3a7bd5\"")
            }
            ParamSpec::Text { default, max_length } if !(1..=MAX_TEXT).contains(max_length) || default.chars().count() > *max_length => {
                bad(&format!("`maxLength` must be 1-{MAX_TEXT}, and the default no longer"))
            }
            ParamSpec::NumberList { min, max, default, min_items, max_items } => {
                if !(min.is_finite() && max.is_finite()) || min > max || default.iter().any(|x| !x.is_finite()) {
                    return bad("bad range");
                }
                if !(1..=MAX_LIST).contains(max_items) || min_items > max_items || !(*min_items..=*max_items).contains(&default.len()) {
                    return bad(&format!("`minItems` and `maxItems` must be 0-{MAX_LIST}, `maxItems` at least 1, and the default that many"));
                }
                Ok(())
            }
            ParamSpec::File { extensions, max_files } => {
                if !(1..=MAX_FILES).contains(max_files) {
                    return bad(&format!("`maxFiles` must be 1-{MAX_FILES}"));
                }
                if extensions.len() > MAX_EXTENSIONS {
                    return bad(&format!("at most {MAX_EXTENSIONS} `extensions`"));
                }
                check_extensions(extensions).or_else(|e| bad(&e))
            }
            _ => Ok(()),
        }
    }
}

/// The manifest a plug-in carries in its [`MANIFEST_SECTION`] custom section or returns from
/// `vc_manifest` (UTF-8 JSON).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// Stable id, `[A-Za-z0-9._-]{1,64}` (reverse-DNS style is recommended: `org.example.tidy`).
    pub id: String,
    /// Menu label.
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub kind: Kind,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// The plug-in API level it was built for, 1 to [`API_LEVEL`] (1 when left out).
    #[serde(default = "first_api", skip_serializing_if = "is_first_api")]
    pub api: u32,
    /// The permissions it asks for ([`crate::permissions`]), which the user approves when it is
    /// installed. Left out, it gets the ones its kind implies ([`Permission::implied`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<String>>,
    /// The kinds of object a filter or a panel asks to be given besides paths and compound paths, by
    /// [`InputKind::name`]: only a filter at `api` 2 or later, or a panel at [`PANEL_INPUTS_API`] or
    /// later, whose `permissions` list `doc.read` lists them. Left out or empty, it is given paths
    /// and compound paths alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "input_names")]
    pub inputs: Vec<String>,
    /// The objects a filter reads without explicit `ids`. A non-selection scope needs
    /// [`SCOPE_API`] and a permissions list containing `doc.read`.
    #[serde(default, skip_serializing_if = "InputScope::is_selection", deserialize_with = "scope_name")]
    pub input_scope: InputScope,
    /// The kinds of content an importer returns besides paths and compound paths, by
    /// [`OutputKind::name`]: only an importer at `api` 4 or later lists them. Left out or empty, it
    /// returns paths and compound paths alone.
    #[serde(default, rename = "outputKinds", skip_serializing_if = "Vec::is_empty", deserialize_with = "output_kind_names")]
    pub output_kinds: Vec<String>,
    /// The kinds among `inputs` the filter may change, by [`InputKind::name`]: only a filter at
    /// `api` 3 or later whose `permissions` list `doc.read` and `doc.write` lists them. Left out or
    /// empty, every kind it reads stays read-only.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "write_names")]
    pub writes: Vec<String>,
    /// The typed input kinds a filter may explicitly delete with `{"id": …, "delete": true}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "delete_input_names")]
    pub delete_inputs: Vec<String>,
    /// The parts of the document a run is given in `_context.document`, by
    /// [`ContextSection::name`]: only a filter, or a live effect with `commands` (for its command
    /// runs), at `api` 3 or later whose `permissions` list `doc.read` lists them. Left out or empty,
    /// a run is given none.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "context_names")]
    pub context: Vec<String>,
    /// Parameters in declaration (dialog) order; a JSON object `{"name": spec, …}` in the manifest.
    #[serde(default, deserialize_with = "ordered_params", serialize_with = "params_as_object")]
    pub params: Vec<(String, Param)>,
    /// An exporter's or an importer's file extensions, lower case and without the dot; the first is
    /// the one an exporter's files get. Only exporters and importers declare them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    /// The events a panel asks for besides those of its own fields (`panelEvents`). Only panels
    /// declare them.
    #[serde(default, rename = "panelEvents", skip_serializing_if = "Vec::is_empty")]
    pub panel_events: Vec<PanelEvent>,
    /// The toolbar group a tool joins, by the id of the group's first tool (one of
    /// [`crate::tool::GROUPS`]). Every tool gives it, and only a tool does.
    #[serde(default, rename = "toolGroup", skip_serializing_if = "Option::is_none", deserialize_with = "tool_key")]
    pub tool_group: Option<String>,
    /// The icon of a tool, one of [`crate::tool::ICONS`] (the first of them when left out). Only a
    /// tool gives it.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "tool_key")]
    pub icon: Option<String>,
    /// The icon a tool draws itself, as an SVG document, shown in place of `icon`
    /// ([`crate::tool_icon::ToolIcon`]). Only a tool gives it. Hosts from before [`TOOL_ICON_API`]
    /// ignore the key, so a tool of any level may give it beside an `icon` for them.
    #[serde(default, rename = "iconSvg", skip_serializing_if = "Option::is_none", deserialize_with = "tool_key")]
    pub icon_svg: Option<String>,
    /// The pointer shown while a tool is chosen, one of [`crate::tool::CURSORS`] (the first of them
    /// when left out). Only a tool gives it.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "tool_key")]
    pub cursor: Option<String>,
    /// An importer whose files File › Place also reads (`file.place`), into the open document as one
    /// group ([`crate::import::Mode::Place`]): `true` when the manifest has `"place": true`. Only an
    /// importer sets it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub place: bool,
    /// An importer at `api` 10 that is handed no bytes of its file and reads the ranges it needs with
    /// `vc_import_read` ([`crate::host::IMPORTS`]): `true` when the manifest has `"readsParts": true`.
    /// Only an importer sets it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_parts: bool,
    /// How much a run may compute: only a filter or an exporter may be [`Budget::Heavy`].
    #[serde(default, skip_serializing_if = "Budget::is_light")]
    pub budget: Budget,
    /// A live effect at `api` 2 that returns painted pieces ([`crate::painted`]): `true` when the
    /// manifest has `"paintOutput": true`, the only value the key may hold.
    #[serde(default, rename = "paintOutput", skip_serializing_if = "std::ops::Not::not")]
    pub paint_output: bool,
    /// A live effect at `api` 3 that declares `paintOutput` and whose pieces, and their fills and
    /// strokes, may also carry opacity, a blending mode and effects ([`crate::painted`]): `true`
    /// when the manifest has `"appearanceOutput": true`, the only value the key may hold.
    #[serde(default, rename = "appearanceOutput", skip_serializing_if = "std::ops::Not::not")]
    pub appearance_output: bool,
    /// The menu commands it adds, in menu order (a filter or a live effect only).
    #[serde(default, deserialize_with = "ordered_commands", skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<Command>,
    /// The VectorCraft commands a run may call with `vc_call` (exact command ids, such as
    /// `object.transform`), or a panel's answer may run: only a filter with the usual budget or a
    /// panel whose `permissions` list `commands` lists any ([`Manifest::validate`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command_allowlist: Vec<String>,
    /// The events it reacts to, by [`Event::name`]: only a module at `api` 2 or later whose
    /// `permissions` list `events` lists any, and it exports `vc_event` ([`crate::events`]). Left
    /// out or empty, it reacts to none.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "event_names")]
    pub events: Vec<String>,
    /// What runs its code: WebAssembly when left out, or `"js"` for a JavaScript filter.
    #[serde(default, skip_serializing_if = "Runtime::is_wasm")]
    pub runtime: Runtime,
    /// Its name, command labels and parameter text in other languages, shown in place of the
    /// manifest's own when the UI is in one of them ([`crate::translations`]).
    #[serde(default, skip_serializing_if = "Translations::is_empty")]
    pub translations: Translations,
}

impl Manifest {
    /// Parses and validates manifest JSON.
    pub fn parse(bytes: &[u8]) -> Result<Manifest> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::Manifest(format!("manifest is {} bytes (limit {MAX_MANIFEST_BYTES})", bytes.len())));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Manifest("manifest is not UTF-8".into()))?;
        Manifest::parse_text(text)
    }

    /// [`Manifest::parse`] without its size limit, for JSON that holds other keys besides the
    /// manifest's (a JavaScript plug-in's `source`), whose caller checks the manifest's size. Keys
    /// the manifest doesn't declare are ignored, and `params` keep the order the text gives them.
    pub(crate) fn parse_text(text: &str) -> Result<Manifest> {
        let value = serde_json::from_str::<Value>(text).ok();
        let not_true = |key: &str| value.as_ref().is_some_and(|v| v.get(key).is_some_and(|p| *p != Value::Bool(true)));
        if not_true("paintOutput") {
            return Err(Error::Manifest("`paintOutput` may only be true".into()));
        }
        if not_true("appearanceOutput") {
            return Err(Error::Manifest("`appearanceOutput` may only be true".into()));
        }
        let mut man: Manifest = serde_json::from_str(text).map_err(|e| Error::Manifest(format!("manifest: {e}")))?;
        // Below the level that adds tools, their keys are ignored like any other key this host
        // doesn't read.
        if man.api < TOOL_API && man.kind != Kind::Tool {
            (man.tool_group, man.icon, man.cursor) = (None, None, None);
        }
        if man.api < TOOL_ICON_API && man.kind != Kind::Tool {
            man.icon_svg = None;
        }
        man.validate()?;
        man.read_places()?;
        Ok(man)
    }

    /// The manifest of a module still being loaded.
    pub(crate) fn placeholder() -> Manifest {
        Manifest {
            id: String::new(),
            name: String::new(),
            version: String::new(),
            kind: Kind::Filter,
            description: String::new(),
            author: String::new(),
            api: 1,
            permissions: None,
            inputs: Vec::new(),
            input_scope: InputScope::Selection,
            output_kinds: Vec::new(),
            writes: Vec::new(),
            delete_inputs: Vec::new(),
            context: Vec::new(),
            params: Vec::new(),
            extensions: Vec::new(),
            panel_events: Vec::new(),
            tool_group: None,
            icon: None,
            icon_svg: None,
            cursor: None,
            place: false,
            reads_parts: false,
            budget: Budget::Light,
            paint_output: false,
            appearance_output: false,
            commands: Vec::new(),
            command_allowlist: Vec::new(),
            events: Vec::new(),
            runtime: Runtime::Wasm,
            translations: Translations::default(),
        }
    }

    /// The manifest command `c` runs with: this one with `c`'s label as its name and `c`'s
    /// parameters as its own, so dialogs show them and [`Manifest::resolve_params`] checks them,
    /// and with `c`'s text in each language as its translations.
    pub fn for_command(&self, c: &Command) -> Manifest {
        Manifest {
            name: c.label.clone(),
            params: c.params.clone(),
            commands: Vec::new(),
            input_scope: c.input_scope.unwrap_or(self.input_scope),
            translations: self.command_translations(c),
            ..self.clone()
        }
    }

    /// The command with id `id`.
    pub fn command(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|c| c.id == id)
    }

    /// Reads each command's `menu` into its [`Command::place`] at
    /// [`crate::permissions::MENU_API`] and later, and drops it below that level, where the key is
    /// ignored. A `menu` that names a menu outside [`MENU_PLACES`], has the wrong shape or is given
    /// twice is refused, and the error names the command.
    fn read_places(&mut self) -> Result<()> {
        let reads = self.api >= permissions::MENU_API;
        for (i, c) in self.commands.iter_mut().enumerate() {
            let menus = std::mem::take(&mut c.declared_menu);
            if !reads {
                continue;
            }
            let name = command_name(i, &c.id);
            let read = match menus.as_slice() {
                [] => continue,
                [menu] => MenuPlace::read(menu),
                _ => {
                    let key = "menu";
                    Err(format!("duplicate field `{key}`"))
                }
            };
            (c.place, c.context) = read.map_err(|e| Error::Manifest(format!("command {name}: {e}")))?;
        }
        // Each context menu lists at most MAX_CONTEXT_COMMANDS of the plug-in's commands; the
        // error names the first command past that.
        for menu in [ContextMenu::Canvas, ContextMenu::Layers] {
            let mut listed = self.commands.iter().enumerate().filter(|(_, c)| c.context.iter().any(|p| p.menu == menu));
            if let Some((i, c)) = listed.nth(MAX_CONTEXT_COMMANDS) {
                let (name, key) = (command_name(i, &c.id), "menu.context");
                let e = format!("`{key}`: a plug-in may put at most {MAX_CONTEXT_COMMANDS} commands in each context menu");
                return Err(Error::Manifest(format!("command {name}: {e}")));
            }
        }
        Ok(())
    }

    /// The commands context menu `menu` lists (`menu.context`), in manifest order, each with when
    /// its item can be chosen.
    pub fn context_commands(&self, menu: ContextMenu) -> impl Iterator<Item = (&Command, Option<ContextWhen>)> {
        self.commands.iter().filter_map(move |c| c.context.iter().find(|p| p.menu == menu).map(|p| (c, p.when)))
    }

    /// Checks what the module declared: its id, name and text lengths, its extensions, a budget its
    /// kind may have (only a filter or an exporter may be heavy), and each parameter and its dialog layout.
    fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Manifest(format!("invalid id {:?}: use 1-64 characters from A-Z a-z 0-9 . _ -", self.id)));
        }
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err(Error::Manifest("`name` must be 1-64 printable characters".into()));
        }
        if self.version.len() > 32 || self.description.len() > 1024 || self.author.len() > 128 {
            return Err(Error::Manifest("`version`, `description` or `author` is too long".into()));
        }
        if !(1..=API_LEVEL).contains(&self.api) {
            return Err(Error::Manifest(format!("`api` is {}; this host implements plug-in API levels 1 to {API_LEVEL}", self.api)));
        }
        if let Some(names) = &self.permissions
            && let Some(host) =
                permissions::validate(self.kind, !self.commands.is_empty(), names)?.into_iter().find(|p| permissions::HOST.contains(p))
            && self.api < PROGRESS_API
        {
            let permission = host.name();
            return Err(Error::Manifest(format!("permission `{permission}` needs plug-in API level {PROGRESS_API}: give `api` {PROGRESS_API}")));
        }
        self.validate_inputs()?;
        self.validate_scope(self.input_scope, false)?;
        self.validate_output_kinds()?;
        self.validate_typed_output("writes", &self.writes, WRITES_API)?;
        self.validate_typed_output("deleteInputs", &self.delete_inputs, DELETE_INPUTS_API)?;
        self.validate_context()?;
        if self.paint_output && (self.kind != Kind::Effect || self.api < 2) {
            return Err(Error::Manifest("`paintOutput` is only for a live effect (`kind` \"effect\") at `api` 2".into()));
        }
        if self.appearance_output && (!self.paint_output || self.api < APPEARANCE_API) {
            return Err(Error::Manifest("`appearanceOutput` is only for a live effect that declares `paintOutput`, at `api` 3".into()));
        }
        self.validate_extensions()?;
        self.validate_panel_events()?;
        // Installing a panel always asks the user: its manifest lists what it may do.
        if self.kind == Kind::Panel && self.permissions.is_none() {
            return Err(Error::Manifest("a panel lists its `permissions`, `ui.panel` among them".into()));
        }
        self.validate_tool()?;
        if self.place && self.kind != Kind::Importer {
            return Err(Error::Manifest("`place` is only for an importer (`kind` \"importer\")".into()));
        }
        self.validate_reads_parts()?;
        match (self.budget, self.kind) {
            (Budget::Light, _) | (Budget::Heavy, Kind::Filter | Kind::Exporter) => {}
            (Budget::Heavy, Kind::Effect) => {
                return Err(Error::Manifest("a live effect runs while the document is drawn, so it can't be `heavy`".into()));
            }
            (Budget::Heavy, Kind::Importer) => {
                return Err(Error::Manifest("an importer always gets an import's budget: leave `budget` out".into()));
            }
            (Budget::Heavy, Kind::Generator) => {
                return Err(Error::Manifest("a generator always gets the usual budget: leave `budget` out".into()));
            }
            (Budget::Heavy, Kind::Panel) => {
                return Err(Error::Manifest("a panel answers its events while the user waits, so it can't be `heavy`".into()));
            }
            (Budget::Heavy, Kind::Tool) => {
                return Err(Error::Manifest("a tool answers the pointer while the user drags, so it can't be `heavy`".into()));
            }
        }
        self.validate_params()?;
        self.validate_commands()?;
        self.validate_files()?;
        self.validate_allowlist()?;
        self.validate_events()?;
        self.validate_translations()?;
        self.validate_runtime()
    }

    /// A tool needs `api` [`TOOL_API`], lists its `permissions`, names the toolbar group it joins
    /// and may choose its icon and pointer from the host's lists; another kind gives none of those
    /// keys. The permission `ui.hover` needs `api` [`HOVER_API`]. Each error names the key it is
    /// about.
    fn validate_tool(&self) -> Result<()> {
        if self.kind != Kind::Tool {
            let given = [("toolGroup", &self.tool_group), ("icon", &self.icon), ("iconSvg", &self.icon_svg), ("cursor", &self.cursor)];
            return match given.into_iter().find(|(_, v)| v.is_some()) {
                Some((key, _)) => Err(Error::Manifest(format!("only a tool (`kind` \"tool\") declares `{key}`"))),
                None => Ok(()),
            };
        }
        if self.api < TOOL_API {
            return Err(Error::Manifest(format!("a tool needs plug-in API level {TOOL_API}: give `api` {TOOL_API}")));
        }
        // Installing a tool always asks the user: its manifest lists what it may do.
        if self.permissions.is_none() {
            return Err(Error::Manifest("a tool lists its `permissions`, `ui.tool` among them".into()));
        }
        let hovers = self.permissions.iter().flatten().any(|name| name == Permission::UiHover.name());
        if hovers && self.api < HOVER_API {
            return Err(Error::Manifest(format!("the permission `ui.hover` needs plug-in API level {HOVER_API}: give `api` {HOVER_API}")));
        }
        let one_of = |key: &str, what: &str, given: &str, list: &[&str]| {
            if list.contains(&given) {
                return Ok(());
            }
            let shown = permissions::display_text(given, permissions::MAX_SHOWN_FIELD);
            Err(Error::Manifest(format!("`{key}` names an unknown {what} `{shown}`: use {}", list.join(", "))))
        };
        let Some(group) = &self.tool_group else {
            return Err(Error::Manifest(format!("a tool names its toolbar group in `toolGroup`: use {}", crate::tool::GROUPS.join(", "))));
        };
        one_of("toolGroup", "toolbar group", group, crate::tool::GROUPS)?;
        if let Some(icon) = &self.icon {
            one_of("icon", "icon", icon, crate::tool::ICONS)?;
        }
        if let Some(svg) = &self.icon_svg {
            crate::tool_icon::ToolIcon::parse(svg)?;
        }
        match &self.cursor {
            Some(cursor) => one_of("cursor", "pointer", cursor, crate::tool::CURSORS),
            None => Ok(()),
        }
    }

    /// `events` names each [`Event`] at most once, and a list needs `api` 2 or later and the
    /// permission `events`, which needs a list.
    fn validate_events(&self) -> Result<()> {
        for (i, name) in self.events.iter().enumerate() {
            let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
            if Event::parse(name).is_none() {
                return Err(Error::Manifest(format!(
                    "`events` names an unknown event `{shown}`: use selection.changed, document.opened, document.saved, layer.changed, document.changed, document.activated or document.closed"
                )));
            }
            if self.events.get(..i).is_some_and(|before| before.contains(name)) {
                return Err(Error::Manifest(format!("`events` lists `{shown}` twice")));
            }
        }
        let listed = self.permissions.as_ref().is_some_and(|p| p.iter().any(|n| n == Permission::Events.name()));
        if self.events.is_empty() == listed {
            return Err(Error::Manifest("`events` needs the permission `events`, and `events` needs a list of `events`".into()));
        }
        if listed && self.api < EVENTS_API {
            return Err(Error::Manifest(format!("`events` needs plug-in API level {EVENTS_API}: give `api` {EVENTS_API}")));
        }
        Ok(())
    }

    /// The events it reacts to (`events`).
    pub fn event_kinds(&self) -> Vec<Event> {
        self.events.iter().filter_map(|n| Event::parse(n)).collect()
    }

    /// Does it react to `event`?
    pub fn reacts_to(&self, event: Event) -> bool {
        self.events.iter().any(|n| n == event.name())
    }

    /// A JavaScript plug-in (`"runtime": "js"`) is an object filter, and of the host's permissions
    /// it lists only `progress`: its realm has no settings, cache, command calls, picked files or
    /// `vc_event`.
    fn validate_runtime(&self) -> Result<()> {
        if self.runtime == Runtime::Wasm {
            return Ok(());
        }
        if self.kind != Kind::Filter {
            let kind = self.kind.name();
            return Err(Error::Manifest(format!("`runtime` \"js\" is for an object filter (`kind` \"filter\"), not `kind` \"{kind}\"")));
        }
        let listed = self.permissions.as_deref().unwrap_or_default();
        for p in [Permission::Settings, Permission::Cache, Permission::Commands, Permission::Events, Permission::FilesRead] {
            if listed.iter().any(|n| n == p.name()) {
                let name = p.name();
                return Err(Error::Manifest(format!(
                    "a JavaScript plug-in can't list the permission `{name}`: of the host's permissions it may list `progress`"
                )));
            }
        }
        Ok(())
    }

    /// `commandAllowlist` lists at most [`MAX_ALLOWED_COMMANDS`] distinct command ids
    /// ([`valid_allowed_id`]), and only a filter with the usual budget or a panel lists any: a heavy
    /// filter runs in the background, away from the document its commands would change. A list needs
    /// the permission `commands`, and `commands` needs a list.
    fn validate_allowlist(&self) -> Result<()> {
        let listed = self.permissions.as_ref().is_some_and(|p| p.iter().any(|n| n == Permission::Commands.name()));
        if self.command_allowlist.is_empty() == listed {
            return Err(Error::Manifest("`commandAllowlist` needs the permission `commands`, and `commands` needs a `commandAllowlist`".into()));
        }
        if self.command_allowlist.is_empty() {
            return Ok(());
        }
        if !matches!(self.kind, Kind::Filter | Kind::Panel) || self.budget == Budget::Heavy {
            return Err(Error::Manifest("only a filter with the usual budget or a panel declares `commandAllowlist`".into()));
        }
        if self.command_allowlist.len() > MAX_ALLOWED_COMMANDS {
            return Err(Error::Manifest(format!("at most {MAX_ALLOWED_COMMANDS} commands in `commandAllowlist`")));
        }
        for (i, id) in self.command_allowlist.iter().enumerate() {
            if !valid_allowed_id(id) || self.command_allowlist.get(..i).is_some_and(|before| before.contains(id)) {
                let shown = permissions::display_text(id, permissions::MAX_SHOWN_FIELD);
                return Err(Error::Manifest(format!("`commandAllowlist` names `{shown}`, which is not a command id or is listed twice")));
            }
        }
        Ok(())
    }

    /// May a run call command `id` ([`Manifest::command_allowlist`])?
    pub fn allows_call(&self, id: &str) -> bool {
        self.command_allowlist.iter().any(|a| a == id)
    }

    /// Checks each parameter and its dialog layout.
    fn validate_params(&self) -> Result<()> {
        for (i, (k, p)) in self.params.iter().enumerate() {
            if !valid_key(k) {
                return Err(Error::Manifest(format!("invalid parameter name {k:?}")));
            }
            p.spec.validate(k)?;
            p.ui.validate(self, i, k)?;
        }
        let mut ungrouped = std::collections::HashMap::new();
        for (_, p) in self.params.iter().filter(|(_, p)| p.ui.group.is_none()) {
            *ungrouped.entry(p.ui.tab.as_deref()).or_insert(0usize) += 1;
        }
        let shared = ungrouped.remove(&None).unwrap_or_default();
        if shared > MAX_UNGROUPED || ungrouped.values().any(|count| shared + count > MAX_UNGROUPED) {
            return Err(Error::Manifest(format!("at most {MAX_UNGROUPED} parameters outside groups: give the others a `group`")));
        }
        // A tool starts with its defaults, which can take more room written out than in the manifest.
        if self.kind == Kind::Tool {
            let most = crate::tool::MAX_PARAMS_BYTES;
            let defaults: Map<String, Value> = self.params.iter().map(|(k, p)| (k.clone(), p.spec.default_value())).collect();
            if serde_json::to_vec(&defaults).map_or(usize::MAX, |b| b.len()) > most {
                return Err(Error::Manifest(format!("the defaults of `params` are larger than the {most} bytes a tool keeps")));
            }
        }
        Ok(())
    }

    /// A panel lists the events it asks for (`panelEvents`) once each; other kinds list none.
    fn validate_panel_events(&self) -> Result<()> {
        if self.panel_events.is_empty() {
            return Ok(());
        }
        if self.kind != Kind::Panel {
            return Err(Error::Manifest("only a panel declares `panelEvents`".into()));
        }
        for (i, e) in self.panel_events.iter().enumerate() {
            if self.panel_events.get(..i).is_some_and(|before| before.contains(e)) {
                return Err(Error::Manifest(format!("event {e:?} is listed twice in `panelEvents`")));
            }
        }
        Ok(())
    }

    /// `inputs` names each [`InputKind`] at most once, and only a filter at `api` 2 or later, or a
    /// panel at [`PANEL_INPUTS_API`] or later, lists any, with a `permissions` list that holds
    /// `doc.read`: installing it then asks the user to
    /// grant them ([`Manifest::asks_permissions`]).
    fn validate_inputs(&self) -> Result<()> {
        if self.inputs.is_empty() {
            return Ok(());
        }
        let level = match self.kind {
            Kind::Filter => INPUTS_API,
            Kind::Panel => PANEL_INPUTS_API,
            _ => return Err(Error::Manifest("only a filter or a panel declares `inputs`".into())),
        };
        for (i, name) in self.inputs.iter().enumerate() {
            let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
            if InputKind::parse(name).is_none() {
                return Err(Error::Manifest(format!("`inputs` names an unknown object kind `{shown}`: use type, image or symbolInstance")));
            }
            if self.inputs.get(..i).is_some_and(|before| before.contains(name)) {
                return Err(Error::Manifest(format!("`inputs` lists `{shown}` twice")));
            }
        }
        if self.api < level {
            return Err(Error::Manifest(format!("`inputs` needs `api` {level} or later")));
        }
        if !self.permissions.as_ref().is_some_and(|p| p.iter().any(|n| n == Permission::DocRead.name())) {
            return Err(Error::Manifest("`inputs` needs the permission `doc.read`".into()));
        }
        Ok(())
    }

    fn validate_scope(&self, scope: InputScope, command: bool) -> Result<()> {
        if scope.is_selection() {
            return Ok(());
        }
        if !command && self.kind != Kind::Filter {
            return Err(Error::Manifest("only a filter or a command declares `inputScope`".into()));
        }
        if self.api < SCOPE_API {
            return Err(Error::Manifest(format!("`inputScope` needs plug-in API level {SCOPE_API}: give `api` {SCOPE_API}")));
        }
        if !self.permissions.as_ref().is_some_and(|names| names.iter().any(|name| name == Permission::DocRead.name())) {
            return Err(Error::Manifest("`inputScope` needs the permission `doc.read`".into()));
        }
        Ok(())
    }

    /// Only an importer at `api` [`IMPORT_PARTS_API`] or later sets `readsParts`.
    fn validate_reads_parts(&self) -> Result<()> {
        if self.reads_parts && self.kind != Kind::Importer {
            return Err(Error::Manifest("`readsParts` is only for an importer (`kind` \"importer\")".into()));
        }
        if self.reads_parts && self.api < IMPORT_PARTS_API {
            return Err(Error::Manifest(format!("`readsParts` needs plug-in API level {IMPORT_PARTS_API}: give `api` {IMPORT_PARTS_API}")));
        }
        Ok(())
    }

    /// `outputKinds` names each [`OutputKind`] at most once, and only an importer at `api`
    /// [`OUTPUT_KINDS_API`] or later lists any.
    fn validate_output_kinds(&self) -> Result<()> {
        if self.output_kinds.is_empty() {
            return Ok(());
        }
        if self.kind != Kind::Importer {
            return Err(Error::Manifest("only an importer declares `outputKinds`".into()));
        }
        for (i, name) in self.output_kinds.iter().enumerate() {
            let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
            if OutputKind::parse(name).is_none() {
                return Err(Error::Manifest(format!("`outputKinds` names an unknown kind `{shown}`: use type, image, layer or artboard")));
            }
            if self.output_kinds.get(..i).is_some_and(|before| before.contains(name)) {
                return Err(Error::Manifest(format!("`outputKinds` lists `{shown}` twice")));
            }
        }
        if self.api < OUTPUT_KINDS_API {
            return Err(Error::Manifest(format!("`outputKinds` needs plug-in API level {OUTPUT_KINDS_API}: give `api` {OUTPUT_KINDS_API}")));
        }
        Ok(())
    }

    /// A filter can write or delete only a typed kind it reads, and must have document write
    /// permission. Each kind is listed once.
    fn validate_typed_output(&self, key: &str, kinds: &[String], level: u32) -> Result<()> {
        if kinds.is_empty() {
            return Ok(());
        }
        if self.kind != Kind::Filter {
            return Err(Error::Manifest(format!("only a filter declares `{key}`")));
        }
        for (i, name) in kinds.iter().enumerate() {
            let shown = permissions::display_text(name, permissions::MAX_SHOWN_FIELD);
            if InputKind::parse(name).is_none() {
                return Err(Error::Manifest(format!("`{key}` names an unknown object kind `{shown}`: use type, image or symbolInstance")));
            }
            if kinds[..i].contains(name) {
                return Err(Error::Manifest(format!("`{key}` lists `{shown}` twice")));
            }
            if !self.inputs.contains(name) {
                return Err(Error::Manifest(format!("`{key}` lists `{shown}`, which `inputs` doesn't list")));
            }
        }
        if self.api < level {
            return Err(Error::Manifest(format!("`{key}` needs `api` {level} or later")));
        }
        if !self.permissions.as_ref().is_some_and(|names| names.iter().any(|n| n == Permission::DocWrite.name())) {
            return Err(Error::Manifest(format!("`{key}` needs the permission `doc.write`")));
        }
        Ok(())
    }

    /// `context` names each [`ContextSection`] at most once, and only a filter, or a live effect
    /// with commands, at `api` 3 or later lists any, with a `permissions` list that holds
    /// `doc.read`: installing it then asks the user to grant it ([`Manifest::asks_permissions`]).
    fn validate_context(&self) -> Result<()> {
        if self.context.is_empty() {
            return Ok(());
        }
        for (i, name) in self.context.iter().enumerate() {
            if ContextSection::parse(name).is_none() || self.context.get(..i).is_some_and(|before| before.contains(name)) {
                return Err(Error::Manifest(CONTEXT_LIST.into()));
            }
        }
        let runs = self.kind == Kind::Filter || (self.kind == Kind::Effect && !self.commands.is_empty());
        let reads = self.permissions.as_ref().is_some_and(|p| p.iter().any(|n| n == Permission::DocRead.name()));
        if !runs || self.api < CONTEXT_API || !reads {
            return Err(Error::Manifest(
                "`context` is for a filter, or a live effect with `commands`, at `api` 3 or later with the permission `doc.read`".into(),
            ));
        }
        Ok(())
    }

    /// The kinds of content besides paths and compound paths an importer returns (`outputKinds`).
    pub fn output_kinds(&self) -> Vec<OutputKind> {
        self.output_kinds.iter().filter_map(|n| OutputKind::parse(n)).collect()
    }

    /// The parts of the document it asks to be given (`context`).
    pub fn context_sections(&self) -> Vec<ContextSection> {
        self.context.iter().filter_map(|n| ContextSection::parse(n)).collect()
    }

    /// A filter or a live effect lists at most [`MAX_COMMANDS`] commands, each with a distinct
    /// id, a printable label and parameters declared as the manifest's own are. A heavy filter
    /// lists none. The error names the command: its id, or its place in the list.
    fn validate_commands(&self) -> Result<()> {
        if self.commands.is_empty() {
            return Ok(());
        }
        if matches!(self.kind, Kind::Exporter | Kind::Importer | Kind::Generator | Kind::Panel | Kind::Tool) {
            return Err(Error::Manifest("only a filter or a live effect declares `commands`".into()));
        }
        if self.budget == Budget::Heavy {
            return Err(Error::Manifest("a heavy filter runs in the background, so it can't declare `commands`".into()));
        }
        if self.commands.len() > MAX_COMMANDS {
            return Err(Error::Manifest(format!("at most {MAX_COMMANDS} `commands`")));
        }
        for (i, c) in self.commands.iter().enumerate() {
            let name = command_name(i, &c.id);
            if !valid_command_id(&c.id) {
                return Err(Error::Manifest(format!(
                    "command {name}: use an id of 1-{MAX_COMMAND_ID} characters from a-z 0-9 _ that starts with a letter"
                )));
            }
            let label = c.label.trim();
            if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
                return Err(Error::Manifest(format!("command {name}: `label` must be 1-64 printable characters")));
            }
            if self.commands.get(..i).is_some_and(|before| before.iter().any(|b| b.id == c.id)) {
                return Err(Error::Manifest(format!("command {name} is declared twice")));
            }
            let run = self.for_command(c);
            c.input_scope.map_or(Ok(()), |scope| run.validate_scope(scope, true)).and_then(|()| run.validate_params()).map_err(|e| {
                let e = match e {
                    Error::Manifest(why) => why,
                    other => other.to_string(),
                };
                Error::Manifest(format!("command {name}: {e}"))
            })?;
        }
        Ok(())
    }

    /// The kinds of object besides paths and compound paths it asks to be given (`inputs`).
    pub fn input_kinds(&self) -> Vec<InputKind> {
        self.inputs.iter().filter_map(|n| InputKind::parse(n)).collect()
    }

    /// The kinds among those it reads that it may change (`writes`).
    pub fn write_kinds(&self) -> Vec<InputKind> {
        self.writes.iter().filter_map(|n| InputKind::parse(n)).collect()
    }

    /// The kinds among those it reads that it may explicitly delete (`deleteInputs`).
    pub fn delete_kinds(&self) -> Vec<InputKind> {
        self.delete_inputs.iter().filter_map(|n| InputKind::parse(n)).collect()
    }

    /// An exporter or an importer lists 1 to [`MAX_EXTENSIONS`] distinct extensions of 1 to 16
    /// lower-case letters and digits; other kinds list none.
    fn validate_extensions(&self) -> Result<()> {
        let exts = &self.extensions;
        let count_ok = !exts.is_empty() && exts.len() <= MAX_EXTENSIONS;
        match self.kind {
            Kind::Exporter if !count_ok => return Err(Error::Manifest(format!("an exporter declares 1 to {MAX_EXTENSIONS} `extensions`"))),
            Kind::Importer if !count_ok => return Err(Error::Manifest(format!("an importer declares 1 to {MAX_EXTENSIONS} `extensions`"))),
            Kind::Exporter | Kind::Importer => {}
            _ if exts.is_empty() => return Ok(()),
            _ => return Err(Error::Manifest("only an exporter or an importer declares `extensions`".into())),
        }
        check_extensions(exts).map_err(Error::Manifest)
    }

    /// Only a filter's own parameters and a command's may be files ([`ParamSpec::File`]), at `api`
    /// [`FILES_API`] or later with the permission `files.read`, which needs one: a person picks the
    /// files in the dialog of a run they start. One run has at most [`MAX_FILES`] files.
    fn validate_files(&self) -> Result<()> {
        let files = |params: &[(String, Param)]| params.iter().fold(0usize, |sum, (_, p)| sum.saturating_add(p.spec.max_files()));
        let own = files(&self.params);
        if own > 0 && self.kind != Kind::Filter {
            return Err(Error::Manifest("only a filter's parameters or a command's may be of type `file`".into()));
        }
        let most = self.commands.iter().map(|c| files(&c.params)).fold(own, usize::max);
        if most > MAX_FILES {
            return Err(Error::Manifest(format!("the `maxFiles` of one dialog's `file` parameters come to {most}: use at most {MAX_FILES}")));
        }
        let listed = self.permissions.as_ref().is_some_and(|names| names.iter().any(|n| n == Permission::FilesRead.name()));
        if (most > 0) != listed {
            return Err(Error::Manifest(
                "a parameter of type `file` needs the permission `files.read`, and `files.read` needs a parameter of type `file`".into(),
            ));
        }
        if listed && self.api < FILES_API {
            return Err(Error::Manifest(format!("`files.read` needs plug-in API level {FILES_API}: give `api` {FILES_API}")));
        }
        Ok(())
    }

    /// The names of its parameters that are files ([`ParamSpec::File`]).
    pub fn file_params(&self) -> impl Iterator<Item = &str> {
        self.params.iter().filter(|(_, p)| matches!(p.spec, ParamSpec::File { .. })).map(|(k, _)| k.as_str())
    }

    /// The parameters documented the way command and effect parameters are
    /// (`{amount: 0..100 (50), mode: "soft"|"hard" (soft), mono: bool (false)}`).
    pub fn params_doc(&self) -> String {
        let parts: Vec<String> = self
            .params
            .iter()
            .map(|(k, p)| match &p.spec {
                ParamSpec::Number { min, max, default } => format!("{k}: {min}..{max} ({})", default.clamp(*min, *max)),
                ParamSpec::Int { min, max, default } => format!("{k}: int {min}..{max} ({})", (*default).clamp(*min, *max)),
                ParamSpec::Bool { default } => format!("{k}: bool ({default})"),
                ParamSpec::Choice { options, .. } => {
                    let opts: Vec<String> = options.iter().map(|o| format!("{o:?}")).collect();
                    format!("{k}: {} ({})", opts.join("|"), p.spec.default_value().as_str().unwrap_or_default())
                }
                ParamSpec::Text { max_length, .. } => format!("{k}: string of at most {max_length} ({})", p.spec.default_value()),
                ParamSpec::NumberList { min, max, min_items, max_items, .. } => {
                    format!("{k}: {min_items} to {max_items} numbers {min}..{max} ({})", p.spec.default_value())
                }
                ParamSpec::Color { default } => format!("{k}: color object or hex ({})", color_value(default).unwrap_or_default().to_hex()),
                ParamSpec::File { max_files, .. } => format!("{k}: [] (up to {max_files} files a person picks in the plug-in's dialog)"),
            })
            .collect();
        format!("{{{}}}", parts.join(", "))
    }

    /// Every parameter at its default value.
    pub fn defaults(&self) -> Map<String, Value> {
        self.params.iter().map(|(k, p)| (k.clone(), p.spec.default_value())).collect()
    }

    /// What the plug-in may do: the permissions it lists, else every one its kind may list
    /// ([`Permission::allowed`]: a live effect with commands also changes the document and keeps
    /// data with it).
    pub fn permissions(&self) -> Vec<Permission> {
        let commands = !self.commands.is_empty();
        match &self.permissions {
            Some(names) => permissions::validate(self.kind, commands, names).unwrap_or_default(),
            None => Permission::allowed(self.kind, commands).to_vec(),
        }
    }

    /// Does installing it need the user's approval: does it list permissions?
    pub fn asks_permissions(&self) -> bool {
        self.permissions.as_ref().is_some_and(|p| !p.is_empty())
    }

    /// Validates user `params` against the schema: missing keys take their defaults, numbers are
    /// clamped into range (whole numbers rounded), unknown keys are dropped; a value of the wrong
    /// type is an error.
    pub fn resolve_params(&self, params: &Value) -> Result<Map<String, Value>> {
        let given = match params {
            Value::Null => &Map::new(),
            Value::Object(m) => m,
            _ => return Err(Error::Params("plug-in parameters must be a JSON object".into())),
        };
        let mut out = Map::new();
        for (k, p) in &self.params {
            let spec = &p.spec;
            let Some(v) = given.get(k).filter(|v| !v.is_null()) else {
                out.insert(k.clone(), spec.default_value());
                continue;
            };
            let wrong = |what: &str| Error::Params(format!("`{k}` must be {what}"));
            let resolved = match spec {
                ParamSpec::Number { min, max, .. } => json!(v.as_f64().filter(|f| f.is_finite()).ok_or_else(|| wrong("a number"))?.clamp(*min, *max)),
                ParamSpec::Int { min, max, .. } => {
                    // Keep JSON integers exact: f64 cannot represent every i64 or its bounds.
                    let value = if let Some(i) = v.as_i64() {
                        i.clamp(*min, *max)
                    } else if v.is_u64() {
                        // Past i64::MAX, so past any maximum.
                        *max
                    } else {
                        let f = v.as_f64().filter(|f| f.is_finite()).ok_or_else(|| wrong("a number"))?;
                        (f.round() as i64).clamp(*min, *max)
                    };
                    json!(value)
                }
                ParamSpec::Bool { .. } => json!(v.as_bool().ok_or_else(|| wrong("true or false"))?),
                ParamSpec::Choice { options, .. } => {
                    let s = v.as_str().ok_or_else(|| wrong("a string"))?;
                    if !options.iter().any(|o| o == s) {
                        return Err(Error::Params(format!("`{k}` must be one of {}", options.join(", "))));
                    }
                    json!(s)
                }
                ParamSpec::Text { max_length, .. } => {
                    json!(v.as_str().ok_or_else(|| wrong("a string"))?.chars().take(*max_length).collect::<String>())
                }
                ParamSpec::NumberList { min, max, min_items, max_items, .. } => {
                    let items = v.as_array().ok_or_else(|| wrong("a list of numbers"))?;
                    if !(*min_items..=*max_items).contains(&items.len()) {
                        return Err(wrong(&format!("a list of {min_items} to {max_items} numbers")));
                    }
                    let numbers: Option<Vec<f64>> = items.iter().map(|x| x.as_f64().filter(|f| f.is_finite()).map(|f| f.clamp(*min, *max))).collect();
                    json!(numbers.ok_or_else(|| wrong("a list of numbers"))?)
                }
                ParamSpec::Color { .. } => {
                    let c = color_value(v).ok_or_else(|| wrong("a color object or a hex string such as \"#3a7bd5\""))?;
                    serde_json::to_value(c).map_err(|e| Error::Params(format!("`{k}`: {e}")))?
                }
                ParamSpec::File { .. } if v.as_array().is_some_and(Vec::is_empty) => spec.default_value(),
                ParamSpec::File { .. } => {
                    return Err(Error::Params(format!("`{k}`: a person picks its files in the plug-in's dialog; give no value or []")));
                }
            };
            out.insert(k.clone(), resolved);
        }
        Ok(out)
    }
}

/// Reads the `params` object keeping its key order (serde_json's `Map` would sort it).
fn ordered_params<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<(String, Param)>, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Vec<(String, Param)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object of parameter specs")
        }
        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
            let mut out: Vec<(String, Param)> = Vec::new();
            while let Some((k, v)) = map.next_entry::<String, Param>()? {
                if out.len() >= MAX_PARAMS {
                    return Err(serde::de::Error::custom(format!("too many parameters (limit {MAX_PARAMS})")));
                }
                if out.iter().any(|(o, _)| *o == k) {
                    return Err(serde::de::Error::custom(format!("parameter `{k}` is declared twice")));
                }
                out.push((k, v));
            }
            Ok(out)
        }
    }
    d.deserialize_any(V)
}

/// Reads `inputs`: a list of names (`null`: none). Anything else is an error that names the key, as
/// [`Manifest::validate_inputs`] names a wrong entry.
fn input_names<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let wrong = || serde::de::Error::custom("`inputs` must be a list of object kinds: type, image or symbolInstance");
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::Array(names) => names.into_iter().map(|n| if let Value::String(s) = n { Ok(s) } else { Err(wrong()) }).collect(),
        _ => Err(wrong()),
    }
}

const SCOPE_NAMES: &str = "`inputScope` must be selection, activeLayer or document";

fn scope_value(value: Value) -> std::result::Result<InputScope, &'static str> {
    match value {
        Value::String(name) => InputScope::parse(&name).ok_or(SCOPE_NAMES),
        _ => Err(SCOPE_NAMES),
    }
}

/// A manifest scope must name a supported scope. [`ordered_commands`] handles command inheritance.
fn scope_name<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<InputScope, D::Error> {
    scope_value(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

/// Reads `outputKinds`: a list of names (`null`: none). Anything else is an error that names the
/// key, as [`Manifest::validate_output_kinds`] names a wrong entry.
fn output_kind_names<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let wrong = || serde::de::Error::custom("`outputKinds` must be a list of kinds: type, image, layer or artboard");
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::Array(names) => names.into_iter().map(|n| if let Value::String(s) = n { Ok(s) } else { Err(wrong()) }).collect(),
        _ => Err(wrong()),
    }
}

/// Reads one of a tool's keys, `toolGroup`, `icon` and `cursor`: its text (`null`: left out).
/// Another value is kept as its JSON, which [`Manifest::validate_tool`] refuses naming the key when
/// the manifest is one that reads it.
fn tool_key<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Null => None,
        Value::String(s) => Some(s),
        other => Some(other.to_string()),
    })
}

/// Reads `writes` as [`input_names`] reads `inputs`.
fn write_names<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    typed_output_names(d, "writes")
}

fn delete_input_names<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    typed_output_names(d, "deleteInputs")
}

fn typed_output_names<'de, D: serde::Deserializer<'de>>(d: D, key: &str) -> std::result::Result<Vec<String>, D::Error> {
    let wrong = || serde::de::Error::custom(format!("`{key}` must be a list of object kinds: type, image or symbolInstance"));
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::Array(names) => names.into_iter().map(|n| if let Value::String(s) = n { Ok(s) } else { Err(wrong()) }).collect(),
        _ => Err(wrong()),
    }
}

/// Reads `events`: a list of names (`null`: none). Anything else is an error that names the key, as
/// [`Manifest::validate_events`] names a wrong entry.
fn event_names<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let wrong = || serde::de::Error::custom("`events` must be a list of event names, such as selection.changed");
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::Array(names) => names.into_iter().map(|n| if let Value::String(s) = n { Ok(s) } else { Err(wrong()) }).collect(),
        _ => Err(wrong()),
    }
}

/// Reads `context`: a list of names (`null`: none). Anything else is the error
/// [`Manifest::validate_context`] gives a wrong entry.
fn context_names<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::Null => Ok(Vec::new()),
        Value::Array(names) => {
            names.into_iter().map(|n| if let Value::String(s) = n { Ok(s) } else { Err(serde::de::Error::custom(CONTEXT_LIST)) }).collect()
        }
        _ => Err(serde::de::Error::custom(CONTEXT_LIST)),
    }
}

/// Reads the `commands` list one entry at a time from the manifest itself, so each command's
/// `params` keep their declaration order and a repeated parameter is refused. A malformed entry
/// is an error that names it (its id when the id comes before the fault, otherwise its place in
/// the list), and a list is refused at its first entry past [`MAX_COMMANDS`]. A `commands` value,
/// an entry, an `id` or a `label` of the wrong type gets a fixed message of this function's own.
fn ordered_commands<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Command>, D::Error> {
    use serde::de::{Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor};

    /// A visitor's methods for a boolean, a number and a string: each is the error its type's
    /// `wrong()` gives.
    macro_rules! refuse_scalars {
        () => {
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> std::result::Result<Self::Value, E> {
                Err(E::custom(self.wrong()))
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> std::result::Result<Self::Value, E> {
                Err(E::custom(self.wrong()))
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> std::result::Result<Self::Value, E> {
                Err(E::custom(self.wrong()))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> std::result::Result<Self::Value, E> {
                Err(E::custom(self.wrong()))
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> std::result::Result<Self::Value, E> {
                Err(E::custom(self.wrong()))
            }
        };
    }

    /// A string field of an entry: anything else is the error "`{key}` must be a string".
    fn string_field<'de, A: MapAccess<'de>>(map: &mut A, key: &str) -> std::result::Result<std::result::Result<String, String>, A::Error> {
        Ok(match map.next_value::<Value>()? {
            Value::String(s) => Ok(s),
            _ => Err(format!("`{key}` must be a string")),
        })
    }

    /// A command's `params`, read in declaration order.
    struct Params(Vec<(String, Param)>);
    impl<'de> Deserialize<'de> for Params {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            ordered_params(d).map(Params)
        }
    }

    /// The entry at place `.0` in the list.
    struct Entry(usize);
    impl Entry {
        fn wrong(&self) -> String {
            format!("command {} must be an object with an `id` and a `label`", command_name(self.0, ""))
        }
    }
    impl<'de> serde::de::DeserializeSeed<'de> for Entry {
        type Value = Command;
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<Command, D::Error> {
            d.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Entry {
        type Value = Command;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(&self.wrong())
        }
        refuse_scalars!();
        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Command, E> {
            Err(E::custom(self.wrong()))
        }
        fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> std::result::Result<Command, A::Error> {
            Err(A::Error::custom(self.wrong()))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Command, A::Error> {
            let (mut id, mut label, mut params, mut menu) = (None::<String>, None::<String>, None::<Params>, Vec::<Value>::new());
            let mut scope = None::<InputScope>;
            let named = |id: &Option<String>, e: &dyn std::fmt::Display| {
                A::Error::custom(format!("command {}: {e}", command_name(self.0, id.as_deref().unwrap_or_default())))
            };
            // A key and an ignored value can only fail as JSON syntax, which keeps serde's own error.
            while let Some(key) = map.next_key::<String>()? {
                let repeated = match key.as_str() {
                    "id" if id.is_none() => {
                        id = Some(string_field(&mut map, "id")?.map_err(|e| named(&id, &e))?);
                        false
                    }
                    "label" if label.is_none() => {
                        label = Some(string_field(&mut map, "label")?.map_err(|e| named(&id, &e))?);
                        false
                    }
                    "params" if params.is_none() => {
                        params = Some(map.next_value().map_err(|e| named(&id, &e))?);
                        false
                    }
                    "inputScope" if scope.is_none() => {
                        let value = map.next_value::<Value>()?;
                        scope = Some(scope_value(value).map_err(|error| named(&id, &error))?);
                        false
                    }
                    // A repeated `menu` is refused only where the key is read ([`Manifest::parse`]).
                    "menu" => {
                        menu.push(map.next_value().map_err(|e| named(&id, &e))?);
                        false
                    }
                    "id" | "label" | "params" | "inputScope" => true,
                    _ => {
                        map.next_value::<IgnoredAny>()?;
                        false
                    }
                };
                if repeated {
                    return Err(named(&id, &format_args!("duplicate field `{key}`")));
                }
            }
            let Some(id) = id else {
                return Err(named(&None, &"missing field `id`"));
            };
            let Some(label) = label else {
                return Err(named(&Some(id), &"missing field `label`"));
            };
            Ok(Command {
                id,
                label,
                params: params.map(|p| p.0).unwrap_or_default(),
                input_scope: scope,
                place: None,
                context: Vec::new(),
                declared_menu: menu,
            })
        }
    }

    struct List;
    impl List {
        fn wrong(&self) -> &'static str {
            "`commands` must be a list of commands, each with an `id` and a `label`"
        }
    }
    impl<'de> Visitor<'de> for List {
        type Value = Vec<Command>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(self.wrong())
        }
        refuse_scalars!();
        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_map<A: MapAccess<'de>>(self, _: A) -> std::result::Result<Self::Value, A::Error> {
            Err(A::Error::custom(self.wrong()))
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while out.len() < MAX_COMMANDS {
                match seq.next_element_seed(Entry(out.len()))? {
                    Some(c) => out.push(c),
                    None => return Ok(out),
                }
            }
            match seq.next_element::<IgnoredAny>()? {
                Some(_) => Err(A::Error::custom(format!("at most {MAX_COMMANDS} `commands`"))),
                None => Ok(out),
            }
        }
    }

    d.deserialize_any(List)
}

/// How errors name the command at place `i` with id `id`: the id in backticks, escaped and capped
/// as prompts show text, or `[i]` when it has none.
fn command_name(i: usize, id: &str) -> String {
    match id {
        "" => format!("[{i}]"),
        id => format!("`{}`", crate::permissions::display_text(id, crate::permissions::MAX_SHOWN_FIELD)),
    }
}

/// `[a-z][a-z0-9_]*`, 1 to [`MAX_COMMAND_ID`] characters.
fn valid_command_id(id: &str) -> bool {
    id.len() <= MAX_COMMAND_ID
        && id.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn params_as_object<S: serde::Serializer>(p: &[(String, Param)], s: S) -> std::result::Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut m = s.serialize_map(Some(p.len()))?;
    for (k, v) in p {
        m.serialize_entry(k, v)?;
    }
    m.end()
}

/// A command id as a `commandAllowlist` names it: 1 to [`MAX_ALLOWED_ID`] bytes from
/// `A-Za-z0-9._-`, starting with a letter, with no empty part between dots.
pub fn valid_allowed_id(id: &str) -> bool {
    (1..=MAX_ALLOWED_ID).contains(&id.len())
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && id.split('.').all(|part| !part.is_empty())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `[A-Za-z0-9._-]{1,64}`.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `[A-Za-z0-9_]{1,64}`, not starting with `_` and not a key the commands and dialogs use
/// themselves.
fn valid_key(k: &str) -> bool {
    (1..=64).contains(&k.len())
        && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !k.starts_with('_')
        && !matches!(k, "id" | "ids" | "params" | "preview")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const FULL: &str = r#"{"id":"org.example.tone","name":"Tone","version":"1.2","kind":"effect",
        "params":{"amount":{"type":"number","min":0,"max":100,"default":50},
                  "mode":{"type":"choice","options":["soft","hard"],"default":"hard"},
                  "mono":{"type":"bool"},"seed":{"type":"int","min":0,"max":9}}}"#;

    /// Keeps the names of the variants an enum's `Deserialize` accepts, and reads no value.
    struct VariantNames<'a>(&'a mut BTreeSet<&'static str>);

    impl<'de> serde::Deserializer<'de> for VariantNames<'_> {
        type Error = serde::de::value::Error;

        fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> std::result::Result<V::Value, Self::Error> {
            Err(serde::de::Error::custom("not an enum"))
        }

        fn deserialize_enum<V: serde::de::Visitor<'de>>(
            self,
            _: &'static str,
            variants: &'static [&'static str],
            _: V,
        ) -> std::result::Result<V::Value, Self::Error> {
            self.0.extend(variants);
            Err(serde::de::Error::custom("only the names are read"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
            newtype_struct seq tuple tuple_struct map struct identifier ignored_any
        }
    }

    #[test]
    fn the_list_of_kinds_has_every_kind_a_manifest_may_name() {
        let mut accepted = BTreeSet::new();
        Kind::deserialize(VariantNames(&mut accepted)).unwrap_err();
        assert_eq!(accepted, BTreeSet::from(Kind::ALL.map(Kind::name)));
    }

    #[test]
    fn parses_and_keeps_param_order() {
        let m = Manifest::parse(FULL.as_bytes()).unwrap();
        assert_eq!(m.id, "org.example.tone");
        assert_eq!(m.kind, Kind::Effect);
        assert_eq!(m.params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["amount", "mode", "mono", "seed"]);
        assert_eq!(m.params_doc(), r#"{amount: 0..100 (50), mode: "soft"|"hard" (hard), mono: bool (false), seed: int 0..9 (0)}"#);
        assert_eq!(Value::Object(m.defaults()), json!({"amount": 50.0, "mode": "hard", "mono": false, "seed": 0}));
    }

    #[test]
    fn resolves_defaults_clamps_and_rejects_wrong_types() {
        let m = Manifest::parse(FULL.as_bytes()).unwrap();
        let p = m.resolve_params(&json!({"amount": 500, "seed": 3.6, "junk": 1})).unwrap();
        assert_eq!(Value::Object(p), json!({"amount": 100.0, "mode": "hard", "mono": false, "seed": 4}));
        assert!(m.resolve_params(&json!({"amount": "lots"})).is_err());
        assert!(m.resolve_params(&json!({"mode": "medium"})).is_err());
        assert!(m.resolve_params(&json!({"mono": 1})).is_err());
        assert!(m.resolve_params(&json!([1, 2])).is_err());
        assert!(m.resolve_params(&Value::Null).is_ok());
    }

    #[test]
    fn integer_parameters_preserve_precision_and_exact_bounds() {
        let m = Manifest::parse(
            br#"{"id":"org.example.generative","name":"Generative Pattern","kind":"filter",
                "params":{"seed":{"type":"int","min":-9007199254740995,"max":9007199254740995}}}"#,
        )
        .unwrap();
        for (given, expected) in [
            (json!(9007199254740992_i64), 9007199254740992_i64),
            (json!(9007199254740993_i64), 9007199254740993_i64),
            (json!(-9007199254740993_i64), -9007199254740993_i64),
            (json!(i64::MAX), 9007199254740995_i64),
            (json!(i64::MIN), -9007199254740995_i64),
            (json!(u64::MAX), 9007199254740995_i64),
            (json!(1e30), 9007199254740995_i64),
            (json!(-1e30), -9007199254740995_i64),
            (json!(3.6), 4_i64),
        ] {
            let resolved = m.resolve_params(&json!({"seed": given})).unwrap();
            assert_eq!(resolved["seed"], json!(expected), "input: {given}");
        }
    }

    #[test]
    fn numeric_defaults_stay_in_the_declared_range() {
        let m = Manifest::parse(
            br#"{"id":"org.example.defaults","name":"Defaults","kind":"filter",
                "params":{"count":{"type":"int","min":1,"max":10},
                          "seed":{"type":"int","min":-9007199254740995,"max":-9007199254740993,"default":0},
                          "amount":{"type":"number","min":0,"max":100,"default":500}}}"#,
        )
        .unwrap();
        let expected = json!({"count": 1, "seed": -9007199254740993_i64, "amount": 100.0});
        assert_eq!(Value::Object(m.defaults()), expected);
        assert_eq!(
            m.params_doc(),
            "{count: int 1..10 (1), seed: int -9007199254740995..-9007199254740993 (-9007199254740993), amount: 0..100 (100)}"
        );
        for given in [Value::Null, json!({}), json!({"count": null, "seed": null, "amount": null})] {
            assert_eq!(Value::Object(m.resolve_params(&given).unwrap()), expected);
        }
    }

    #[test]
    fn an_exporter_lists_its_extensions_and_other_kinds_list_none() {
        let m = Manifest::parse(br#"{"id":"org.example.plotter","name":"Plotter","kind":"exporter","extensions":["plt","plot"]}"#).unwrap();
        assert_eq!((m.kind, m.extensions.as_slice()), (Kind::Exporter, &["plt".to_string(), "plot".to_string()][..]));
        assert_eq!(serde_json::to_value(&m).unwrap()["extensions"], json!(["plt", "plot"]));
        let filter = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter"}"#).unwrap();
        assert!(serde_json::to_value(&filter).unwrap().get("extensions").is_none());
        for bad in [
            r#"{"id":"a","name":"x","kind":"exporter"}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":[]}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":["PLT"]}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":[".plt"]}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":[""]}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":["abcdefghijklmnopq"]}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":["plt","plt"]}"#,
            r#"{"id":"a","name":"x","kind":"exporter","extensions":["a","b","c","d","e","f","g","h","i"]}"#,
            r#"{"id":"a","name":"x","kind":"filter","extensions":["plt"]}"#,
            r#"{"id":"a","name":"x","kind":"effect","extensions":["plt"]}"#,
            r#"{"id":"a","name":"x","kind":"panel","extensions":["plt"]}"#,
        ] {
            assert!(Manifest::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_panel_is_a_kind_of_its_own() {
        let m = Manifest::parse(br#"{"id":"org.example.shapes","name":"Shapes","kind":"panel","permissions":["ui.panel"]}"#).unwrap();
        assert_eq!(m.kind, Kind::Panel);
        assert_eq!(serde_json::to_value(&m).unwrap()["kind"], json!("panel"));
        assert!(m.asks_permissions(), "installing a panel asks the user");
    }

    /// A panel lists its permissions, `ui.panel` among them, so installing it always asks; it may
    /// name the commands its answers run, which needs `commands` at API level 2.
    #[test]
    fn a_panel_lists_its_permissions_and_the_commands_it_runs() {
        let m = Manifest::parse(
            br#"{"id":"a","name":"x","kind":"panel","api":2,"permissions":["ui.panel","doc.read","commands"],"commandAllowlist":["shape.rectangle"]}"#,
        )
        .unwrap();
        assert!(m.allows_call("shape.rectangle") && !m.allows_call("shape.ellipse"));
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"panel"}"#, "lists its `permissions`"),
            (r#"{"id":"a","name":"x","kind":"panel","permissions":[]}"#, "needs the permission `ui.panel`"),
            (r#"{"id":"a","name":"x","kind":"panel","permissions":["doc.read"]}"#, "needs the permission `ui.panel`"),
            (
                r#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel"],"commandAllowlist":["shape.rectangle"]}"#,
                "needs the permission `commands`",
            ),
            (r#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel","commands"],"commandAllowlist":["shape.rectangle"]}"#, "API level 2"),
            (r#"{"id":"a","name":"x","kind":"panel","api":2,"permissions":["ui.panel","commands"]}"#, "needs a `commandAllowlist`"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A panel may ask for selection events; other kinds ask for none, and no event is listed
    /// twice or unknown. None asked for isn't written back.
    #[test]
    fn a_panel_asks_for_the_events_it_wants() {
        let m = Manifest::parse(br#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel"],"panelEvents":["selection"]}"#).unwrap();
        assert_eq!(m.panel_events, [PanelEvent::Selection]);
        assert_eq!(serde_json::to_value(&m).unwrap()["panelEvents"], json!(["selection"]));
        let quiet = Manifest::parse(br#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel"]}"#).unwrap();
        assert!(quiet.panel_events.is_empty() && serde_json::to_value(&quiet).unwrap().get("panelEvents").is_none());
        for bad in [
            r#"{"id":"a","name":"x","kind":"filter","panelEvents":["selection"]}"#,
            r#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel"],"panelEvents":["selection","selection"]}"#,
            r#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel"],"panelEvents":["tick"]}"#,
            r#"{"id":"a","name":"x","kind":"panel","permissions":["ui.panel"],"panelEvents":"selection"}"#,
        ] {
            assert!(Manifest::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    /// An importer lists the extensions it reads by the exporter's rules, and gets an import's
    /// budget and the `import.read` permission.
    #[test]
    fn an_importer_lists_its_extensions() {
        let m = Manifest::parse(br#"{"id":"org.example.plotter","name":"Plotter","kind":"importer","extensions":["plt","hpgl"]}"#).unwrap();
        assert_eq!((m.kind, m.extensions.as_slice()), (Kind::Importer, &["plt".to_string(), "hpgl".to_string()][..]));
        assert_eq!(serde_json::to_value(&m).unwrap()["kind"], json!("importer"));
        assert_eq!(m.permissions(), [Permission::ImportRead]);
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"importer"}"#, "an importer declares 1 to 8"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":[]}"#, "an importer declares 1 to 8"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["a","b","c","d","e","f","g","h","i"]}"#, "an importer declares 1 to 8"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["Plt"]}"#, "lower-case"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":[".plt"]}"#, "without the dot"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["abcdefghijklmnopq"]}"#, "1-16"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["plt","plt"]}"#, "listed twice"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"budget":"heavy"}"#, "an import's budget"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"permissions":["doc.read"]}"#, "doesn't apply"),
            (r#"{"id":"a","name":"x","kind":"filter","extensions":["plt"]}"#, "only an exporter or an importer"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A generator gets the usual budget and needs `doc.write`, which its manifest implies; it
    /// declares no extensions, commands, inputs or other permissions.
    #[test]
    fn a_generator_writes_art_with_the_usual_budget() {
        let m = Manifest::parse(br#"{"id":"org.example.stars","name":"Stars","kind":"generator"}"#).unwrap();
        assert_eq!((m.kind, m.budget), (Kind::Generator, Budget::Light));
        assert_eq!(serde_json::to_value(&m).unwrap()["kind"], json!("generator"));
        assert_eq!(m.permissions(), [Permission::DocWrite]);
        let listed = Manifest::parse(br#"{"id":"a","name":"x","kind":"generator","permissions":["doc.write"]}"#).unwrap();
        assert_eq!(listed.permissions(), [Permission::DocWrite]);
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"generator","budget":"heavy"}"#, "the usual budget"),
            (r#"{"id":"a","name":"x","kind":"generator","extensions":["plt"]}"#, "only an exporter or an importer"),
            (r#"{"id":"a","name":"x","kind":"generator","permissions":[]}"#, "needs the permission `doc.write`"),
            (r#"{"id":"a","name":"x","kind":"generator","permissions":["doc.write","doc.read"]}"#, "doesn't apply"),
            (r#"{"id":"a","name":"x","kind":"generator","commands":[{"id":"again","label":"Again"}]}"#, "only a filter or a live effect"),
            (r#"{"id":"a","name":"x","kind":"generator","place":true}"#, "`place` is only for an importer"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// Only an importer sets `place`, to a boolean, and it asks for no permission beyond
    /// `import.read`; false, the default, isn't written back.
    #[test]
    fn only_an_importer_places_its_files() {
        let m = Manifest::parse(br#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"place":true}"#).unwrap();
        assert!(m.place);
        assert_eq!(m.permissions(), [Permission::ImportRead]);
        assert_eq!(serde_json::to_value(&m).unwrap()["place"], json!(true));
        for open_only in [
            r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"]}"#,
            r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"place":false}"#,
        ] {
            let m = Manifest::parse(open_only.as_bytes()).unwrap();
            assert!(!m.place && serde_json::to_value(&m).unwrap().get("place").is_none(), "{open_only}");
        }
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"filter","place":true}"#, "`place` is only for an importer"),
            (r#"{"id":"a","name":"x","kind":"exporter","extensions":["plt"],"place":true}"#, "`place` is only for an importer"),
            (r#"{"id":"a","name":"x","kind":"effect","place":true}"#, "`place` is only for an importer"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"place":"yes"}"#, "invalid type"),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"place":1}"#, "invalid type"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// Only an importer at API level 10 sets `readsParts`, to a boolean, and it asks for no permission
    /// beyond `import.read`; false, the default, isn't written back.
    #[test]
    fn only_an_importer_of_level_10_reads_its_file_in_parts() {
        let parse = |rest: &str| Manifest::parse(format!(r#"{{"id":"a","name":"x",{rest}}}"#).as_bytes());
        let m = parse(r#""kind":"importer","api":10,"extensions":["plt"],"readsParts":true"#).unwrap();
        assert!(m.reads_parts);
        assert_eq!(m.permissions(), [Permission::ImportRead]);
        assert_eq!(serde_json::to_value(&m).unwrap()["readsParts"], json!(true));
        let whole = parse(r#""kind":"importer","extensions":["plt"],"readsParts":false"#).unwrap();
        assert!(!whole.reads_parts && serde_json::to_value(&whole).unwrap().get("readsParts").is_none());
        for (bad, says) in [
            (r#""kind":"importer","api":9,"extensions":["plt"],"readsParts":true"#, "`readsParts` needs plug-in API level 10"),
            (r#""kind":"exporter","api":10,"extensions":["plt"],"readsParts":true"#, "`readsParts` is only for an importer"),
            (r#""kind":"filter","api":10,"readsParts":true"#, "`readsParts` is only for an importer"),
            (r#""kind":"importer","api":10,"extensions":["plt"],"readsParts":1"#, "invalid type"),
        ] {
            let e = parse(bad).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A filter or an exporter may ask for a heavy budget; a live effect runs while the document is
    /// drawn and an importer has an import's budget, so they can't. Light, the default, isn't
    /// written back.
    #[test]
    fn only_a_filter_or_an_exporter_asks_for_a_heavy_budget() {
        for asks in [
            r#"{"id":"org.example.route","name":"Route","kind":"filter","budget":"heavy"}"#,
            r#"{"id":"org.example.stitch","name":"Stitch","kind":"exporter","extensions":["pes"],"budget":"heavy"}"#,
        ] {
            let heavy = Manifest::parse(asks.as_bytes()).unwrap();
            assert_eq!(heavy.budget, Budget::Heavy, "{asks}");
            assert_eq!(serde_json::to_value(&heavy).unwrap()["budget"], json!("heavy"), "{asks}");
        }
        for light in [r#"{"id":"a","name":"x","kind":"filter"}"#, r#"{"id":"a","name":"x","kind":"effect","budget":"light"}"#] {
            let m = Manifest::parse(light.as_bytes()).unwrap();
            assert_eq!(m.budget, Budget::Light);
            assert!(serde_json::to_value(&m).unwrap().get("budget").is_none(), "{light}");
        }
        for bad in [
            r#"{"id":"a","name":"x","kind":"effect","budget":"heavy"}"#,
            r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"budget":"heavy"}"#,
            r#"{"id":"a","name":"x","kind":"panel","budget":"heavy"}"#,
            r#"{"id":"a","name":"x","kind":"filter","budget":"huge"}"#,
            r#"{"id":"a","name":"x","kind":"filter","budget":true}"#,
        ] {
            assert!(Manifest::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    /// A manifest lists the permissions it asks for, checked against its kind; without the key it
    /// gets the ones its kind implies, as plug-ins did before manifests listed them, and needs no
    /// approval. `api` is 1 when left out, and a later level is refused.
    #[test]
    fn permissions_and_api_level() {
        let listed = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","api":1,"permissions":["doc.write","doc.read"]}"#).unwrap();
        assert_eq!(listed.permissions(), [Permission::DocRead, Permission::DocWrite]);
        assert!(listed.asks_permissions());
        assert_eq!(serde_json::to_value(&listed).unwrap()["permissions"], json!(["doc.write", "doc.read"]));
        assert!(serde_json::to_value(&listed).unwrap().get("api").is_none(), "level 1 isn't written back");
        let plain = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter"}"#).unwrap();
        assert_eq!((plain.api, plain.asks_permissions()), (1, false));
        assert_eq!(plain.permissions(), [Permission::DocRead, Permission::DocWrite, Permission::State]);
        assert!(serde_json::to_value(&plain).unwrap().get("permissions").is_none());
        let effect = Manifest::parse(br#"{"id":"a","name":"x","kind":"effect"}"#).unwrap();
        assert_eq!(effect.permissions(), [Permission::DocRead, Permission::EffectRender]);
        // A live effect's commands may change the document: one with commands gets `doc.write`
        // and `state` too, and may list them.
        let commands = br#"{"id":"a","name":"x","kind":"effect","commands":[{"id":"c","label":"C"}]}"#;
        let with_commands = Manifest::parse(commands).unwrap();
        assert_eq!(with_commands.permissions(), [Permission::DocRead, Permission::DocWrite, Permission::State, Permission::EffectRender]);
        let listing =
            br#"{"id":"a","name":"x","kind":"effect","permissions":["doc.read","effect.render","doc.write"],"commands":[{"id":"c","label":"C"}]}"#;
        assert_eq!(Manifest::parse(listing).unwrap().permissions(), [Permission::DocRead, Permission::DocWrite, Permission::EffectRender]);
        let without = br#"{"id":"a","name":"x","kind":"effect","permissions":["doc.read","effect.render","doc.write"]}"#;
        assert!(Manifest::parse(without).unwrap_err().to_string().contains("`doc.write` doesn't apply"));
        let exporter = Manifest::parse(br#"{"id":"a","name":"x","kind":"exporter","extensions":["plt"]}"#).unwrap();
        assert_eq!(exporter.permissions(), [Permission::DocRead, Permission::ExportWrite]);
        assert!(!Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","permissions":[]}"#).unwrap().asks_permissions());
        // Level 2 adds `progress`, which only a level-2 manifest may list.
        let level2 = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["progress","doc.read"]}"#).unwrap();
        assert_eq!((level2.api, level2.permissions()), (2, vec![Permission::DocRead, Permission::Progress]));
        assert_eq!(serde_json::to_value(&level2).unwrap()["api"], json!(2));
        let plain2 = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","api":2}"#).unwrap();
        assert!(!plain2.permissions().contains(&Permission::Progress), "never implied");
        let storing = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["cache","settings"]}"#).unwrap();
        assert_eq!(storing.permissions(), [Permission::Settings, Permission::Cache]);
        assert!(!plain2.permissions().iter().any(|p| permissions::HOST.contains(p)), "never implied");
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["doc.read","net.fetch"]}"#, "unknown permission `net.fetch`"),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["ui.tool"]}"#, "doesn't apply to a plug-in of kind `filter`"),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["ui.panel"]}"#, "doesn't apply to a plug-in of kind `filter`"),
            (r#"{"id":"a","name":"x","kind":"effect","permissions":["doc.read"]}"#, "effect.render"),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":"doc.read"}"#, "manifest"),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["progress"]}"#, "`progress` needs plug-in API level 2"),
            (r#"{"id":"a","name":"x","kind":"filter","api":1,"permissions":["progress"]}"#, "`progress` needs plug-in API level 2"),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["settings"]}"#, "`settings` needs plug-in API level 2"),
            (r#"{"id":"a","name":"x","kind":"filter","api":1,"permissions":["doc.read","cache"]}"#, "`cache` needs plug-in API level 2"),
            (r#"{"id":"a","name":"x","kind":"filter","api":0}"#, "`api` is 0"),
            (r#"{"id":"a","name":"x","kind":"filter","api":-1}"#, "manifest"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
        let above = format!(r#"{{"id":"a","name":"x","kind":"filter","api":{}}}"#, API_LEVEL + 1);
        let e = Manifest::parse(above.as_bytes()).unwrap_err().to_string();
        assert!(e.contains(&format!("`api` is {}; this host implements plug-in API levels 1 to {API_LEVEL}", API_LEVEL + 1)), "{e}");
    }

    /// A file parameter starts empty and takes no value: only the host fills it, from what a person
    /// picked.
    #[test]
    fn a_file_parameter_takes_no_value() {
        let m = Manifest::parse(
            br#"{"id":"a","name":"x","kind":"filter","api":8,"permissions":["files.read"],
                "params":{"art":{"type":"file","extensions":["svg","png"],"maxFiles":3},"n":{"type":"int"},"any":{"type":"file"}}}"#,
        )
        .unwrap();
        assert_eq!(m.file_params().collect::<Vec<_>>(), ["art", "any"]);
        assert_eq!(m.params[0].1.spec, ParamSpec::File { extensions: vec!["svg".into(), "png".into()], max_files: 3 });
        assert_eq!(m.params[2].1.spec, ParamSpec::File { extensions: vec![], max_files: 1 });
        assert_eq!(Manifest::parse(&serde_json::to_vec(&m).unwrap()).unwrap(), m, "the manifest is written as it is read");
        for none in [json!({}), json!({"art": null}), json!({"art": []})] {
            assert_eq!(m.resolve_params(&none).unwrap()["art"], json!([]), "{none}");
        }
        for given in [json!("/etc/hosts"), json!(["art.svg"]), json!([{"handle": 1, "name": "art.svg", "size": 4}]), json!(1), json!({})] {
            let e = m.resolve_params(&json!({"art": given})).unwrap_err().to_string();
            assert!(e.contains("`art`: a person picks its files in the plug-in's dialog"), "{given}: {e}");
        }
        assert!(m.params_doc().starts_with("{art: [] (up to 3 files a person picks in the plug-in's dialog)"), "{}", m.params_doc());
    }

    /// Files are picked in the dialog of a run a person starts, so only a filter's parameters and a
    /// command's are files, with their permission and API level, and one dialog holds a limited number.
    #[test]
    fn file_parameters_need_a_dialog_a_permission_and_level_8() {
        let filter = |rest: &str| format!(r#"{{"id":"a","name":"x","kind":"filter",{rest}}}"#);
        let file = |spec: &str| filter(&format!(r#""api":8,"permissions":["files.read"],"params":{{"f":{{"type":"file"{spec}}}}}"#));
        let effect = |rest: &str| {
            format!(
                r#"{{"id":"a","name":"x","kind":"effect","api":8,"permissions":["doc.read","effect.render","files.read"],
                    "commands":[{{"id":"load","label":"Load","params":{{"f":{{"type":"file"}}}}}}]{rest}}}"#
            )
        };
        let command = Manifest::parse(effect("").as_bytes()).unwrap();
        assert_eq!(command.for_command(&command.commands[0]).file_params().collect::<Vec<_>>(), ["f"]);
        assert_eq!(command.file_params().count(), 0);
        let both = "`files.read` needs a parameter of type `file`";
        for (bad, says) in [
            (effect(r#","params":{"g":{"type":"file"}}"#), "only a filter's parameters or a command's may be of type `file`"),
            (r#"{"id":"a","name":"x","kind":"generator","api":8,"params":{"f":{"type":"file"}}}"#.to_string(), "only a filter's parameters"),
            (
                r#"{"id":"a","name":"x","kind":"tool","api":8,"permissions":["ui.tool"],"toolGroup":"rectangle","params":{"f":{"type":"file"}}}"#
                    .to_string(),
                "only a filter's parameters",
            ),
            (filter(r#""api":8,"params":{"f":{"type":"file"}}"#), both),
            (filter(r#""api":8,"permissions":["doc.read"],"params":{"f":{"type":"file"}}"#), both),
            (filter(r#""api":8,"permissions":["files.read"]"#), both),
            (filter(r#""api":7,"permissions":["files.read"],"params":{"f":{"type":"file"}}"#), "`files.read` needs plug-in API level 8"),
            (file(r#","maxFiles":0"#), "parameter `f`: `maxFiles` must be 1-32"),
            (file(r#","maxFiles":33"#), "parameter `f`: `maxFiles` must be 1-32"),
            (file(r#","extensions":["SVG"]"#), "parameter `f`: extension \"SVG\": use 1-16 lower-case letters and digits"),
            (file(r#","extensions":["svg","svg"]"#), "extension \"svg\" is listed twice"),
            (file(r#","extensions":["a","b","c","d","e","f","g","h","i"]"#), "at most 8 `extensions`"),
            (
                filter(r#""api":8,"permissions":["files.read"],"params":{"f":{"type":"file","maxFiles":32},"g":{"type":"file"}}"#),
                "come to 33: use at most 32",
            ),
            (
                filter(r#""runtime":"js","script":"a.js","api":8,"permissions":["files.read"],"params":{"f":{"type":"file"}}"#),
                "a JavaScript plug-in can't list the permission `files.read`",
            ),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A tool at `api` 8 lists its permissions and names its toolbar group; its icon and pointer
    /// come from the host's lists. Each error names the key it is about, the keys of other kinds
    /// are refused, and a manifest for an earlier level may still hold keys of those names.
    #[test]
    fn a_tool_names_its_group_icon_and_cursor() {
        let tool = |extra: Value| {
            let mut m = json!({"id": "a", "name": "x", "kind": "tool", "api": 8, "permissions": ["ui.tool"], "toolGroup": "rectangle"});
            for (k, v) in extra.as_object().unwrap() {
                m[k] = v.clone();
            }
            Manifest::parse(m.to_string().as_bytes())
        };
        let plain = tool(json!({})).unwrap();
        assert_eq!((plain.kind, plain.tool_group.as_deref(), &plain.icon, &plain.cursor), (Kind::Tool, Some("rectangle"), &None, &None));
        assert_eq!(plain.permissions(), [Permission::UiTool]);
        assert!(plain.asks_permissions(), "installing a tool always asks");
        let all = tool(json!({"icon": "ruler", "cursor": "pen", "permissions": ["doc.read", "doc.write", "ui.tool"]})).unwrap();
        let written = serde_json::to_value(&all).unwrap();
        assert_eq!((&written["toolGroup"], &written["icon"], &written["cursor"]), (&json!("rectangle"), &json!("ruler"), &json!("pen")));
        assert!(tool(json!({"toolGroup": "pen"})).is_ok(), "another drawing group");
        assert!(tool(json!({"icon": "star"})).is_ok(), "another icon of the list");
        let hovers = tool(json!({"api": HOVER_API, "permissions": ["ui.hover", "ui.tool"]})).unwrap();
        assert_eq!(hovers.permissions(), [Permission::UiTool, Permission::UiHover]);
        for (extra, says) in [
            (json!({"toolGroup": null}), "names its toolbar group in `toolGroup`"),
            (json!({"toolGroup": "selection"}), "`toolGroup` names an unknown toolbar group `selection`"),
            (json!({"toolGroup": 3}), "`toolGroup` names an unknown toolbar group `3`"),
            (json!({"icon": "nope"}), "`icon` names an unknown icon `nope`"),
            (json!({"icon": {"svg": ""}}), "`icon` names an unknown icon"),
            (json!({"cursor": "none"}), "`cursor` names an unknown pointer `none`"),
            (json!({"permissions": null}), "a tool lists its `permissions`"),
            (json!({"permissions": ["doc.read"]}), "needs the permission `ui.tool`"),
            (json!({"api": 7}), "a tool needs plug-in API level 8"),
            (json!({"api": HOVER_API - 1, "permissions": ["ui.tool", "ui.hover"]}), "`ui.hover` needs plug-in API level 10"),
            (json!({"api": HOVER_API, "permissions": ["ui.hover"]}), "needs the permission `ui.tool`"),
            (json!({"budget": "heavy"}), "a tool answers the pointer while the user drags"),
            (json!({"commands": [{"id": "c", "label": "C"}]}), "only a filter or a live effect declares `commands`"),
            (json!({"commandAllowlist": ["shape.rectangle"]}), "`commandAllowlist` needs the permission `commands`"),
            (json!({"events": ["selection.changed"]}), "`events` needs the permission `events`"),
            (json!({"panelEvents": ["selection"]}), "only a panel declares `panelEvents`"),
            (json!({"inputs": ["type"]}), "only a filter or a panel declares `inputs`"),
            (json!({"writes": ["type"]}), "only a filter declares `writes`"),
            (json!({"extensions": ["plt"]}), "extensions"),
            (json!({"place": true}), "`place` is only for an importer"),
            (json!({"paintOutput": true}), "`paintOutput` is only for a live effect"),
            (json!({"runtime": "js"}), "`runtime` \"js\" is for an object filter"),
        ] {
            let e = tool(extra.clone()).unwrap_err().to_string();
            assert!(e.contains(says), "{extra}: {e}");
        }
        // Each 0 of the defaults is 0.0 in the options, so they outgrow the limit the manifest is within.
        let lists = |n: usize| {
            let list = json!({"type": "numberList", "min": 0, "max": 1, "maxItems": MAX_LIST, "default": vec![0; MAX_LIST]});
            tool(json!({"params": (0..n).map(|i| (format!("list{i}"), list.clone())).collect::<Map<_, _>>()}))
        };
        assert!(lists(32).is_ok());
        let e = lists(64).unwrap_err().to_string();
        assert!(e.contains("the defaults of `params` are larger than the 65536 bytes"), "{e}");
        for key in ["toolGroup", "icon", "cursor"] {
            let filter = |api: u32| {
                let mut m = json!({"id": "a", "name": "x", "kind": "filter", "api": api});
                m[key] = json!("rectangle");
                Manifest::parse(m.to_string().as_bytes())
            };
            let e = filter(8).unwrap_err().to_string();
            assert!(e.contains(&format!("only a tool (`kind` \"tool\") declares `{key}`")), "{e}");
            let old = filter(7).unwrap();
            assert!(old.tool_group.is_none() && old.icon.is_none() && old.cursor.is_none(), "`{key}` is ignored below level 8");
        }
    }

    /// A tool of any level may bring its own icon beside a named one, a drawing the host refuses
    /// refuses the manifest, and another kind may not give the key from the level that adds it.
    #[test]
    fn a_tool_may_bring_its_own_icon() {
        let parse = |kind: &str, api: u32, svg: &str| {
            let mut m = json!({"id": "a", "name": "x", "kind": kind, "api": api, "iconSvg": svg});
            if kind == "tool" {
                (m["permissions"], m["toolGroup"], m["icon"]) = (json!(["ui.tool"]), json!("pen"), json!("star"));
            }
            Manifest::parse(m.to_string().as_bytes())
        };
        let svg = r#"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="teal"/></svg>"#;
        for api in [TOOL_API, TOOL_ICON_API] {
            let tool = parse("tool", api, svg).unwrap();
            assert_eq!((tool.icon.as_deref(), tool.icon_svg.as_deref()), (Some("star"), Some(svg)), "api {api}");
            assert_eq!(serde_json::to_value(&tool).unwrap()["iconSvg"], json!(svg));
            let e = parse("tool", api, &svg.replace("teal", "#088")).unwrap_err().to_string();
            assert!(e.contains("`iconSvg`: `fill` is `#088`"), "{e}");
        }
        let e = parse("filter", TOOL_ICON_API, svg).unwrap_err().to_string();
        assert!(e.contains("declares `iconSvg`"), "{e}");
        assert!(parse("filter", TOOL_ICON_API - 1, svg).unwrap().icon_svg.is_none(), "ignored below the level that adds it");
    }

    #[test]
    fn scoped_input_requires_permission_and_preserves_command_overrides() {
        let mut manifest = serde_json::json!({
            "id": "scope", "name": "Scope", "kind": "filter", "api": SCOPE_API,
            "permissions": ["doc.read"], "inputScope": "activeLayer",
            "commands": [
                {"id": "inherit", "label": "Inherit"},
                {"id": "selected", "label": "Selected", "inputScope": "selection"},
                {"id": "all", "label": "All", "inputScope": "document"}
            ]
        });
        let installed = Manifest::parse(manifest.to_string().as_bytes()).unwrap();
        let scopes = installed.commands.iter().map(|c| installed.for_command(c).input_scope).collect::<Vec<_>>();
        assert_eq!(scopes, [InputScope::ActiveLayer, InputScope::Selection, InputScope::Document]);
        manifest["api"] = serde_json::json!(SCOPE_API - 1);
        assert!(Manifest::parse(manifest.to_string().as_bytes()).unwrap_err().to_string().contains("needs plug-in API level"));
        manifest["api"] = serde_json::json!(SCOPE_API);
        manifest["inputScope"] = Value::Null;
        assert!(Manifest::parse(manifest.to_string().as_bytes()).unwrap_err().to_string().contains(SCOPE_NAMES));
        manifest["inputScope"] = serde_json::json!("activeLayer");
        manifest["commands"][0]["inputScope"] = Value::Null;
        assert!(Manifest::parse(manifest.to_string().as_bytes()).unwrap_err().to_string().contains(SCOPE_NAMES));
        manifest["commands"][0].as_object_mut().unwrap().remove("inputScope");
        manifest["permissions"] = serde_json::json!([]);
        assert!(Manifest::parse(manifest.to_string().as_bytes()).unwrap_err().to_string().contains("needs the permission"));
    }

    #[test]
    fn typed_filter_deletion_manifest_checks_api_kinds_and_document_permissions() {
        let valid = serde_json::json!({
            "id": "delete", "name": "Delete", "kind": "filter", "api": DELETE_INPUTS_API,
            "permissions": ["doc.read", "doc.write"],
            "inputs": ["type", "image", "symbolInstance"],
            "deleteInputs": ["type", "image", "symbolInstance"]
        });
        let parse = |value: &Value| Manifest::parse(value.to_string().as_bytes());
        assert_eq!(parse(&valid).unwrap().delete_kinds(), InputKind::ALL);
        for (key, value, reason) in [
            ("api", serde_json::json!(DELETE_INPUTS_API - 1), "`deleteInputs` needs `api`"),
            ("permissions", serde_json::json!(["doc.read"]), "`deleteInputs` needs the permission `doc.write`"),
            ("deleteInputs", serde_json::json!(["type", "type"]), "`deleteInputs` lists `type` twice"),
            ("inputs", serde_json::json!(["image", "symbolInstance"]), "which `inputs` doesn't list"),
            ("deleteInputs", serde_json::json!(["layer"]), "unknown object kind `layer`"),
        ] {
            let mut manifest = valid.clone();
            manifest[key] = value;
            let err = parse(&manifest).unwrap_err().to_string();
            assert!(err.contains(reason), "{err}");
        }
    }

    /// An importer at `api` 4 lists the kinds it returns besides paths (`outputKinds`), each once;
    /// another kind of plug-in, an earlier level, an unknown kind or a repeat is refused naming
    /// `outputKinds`. Left out or empty, it lists none and isn't written back.
    #[test]
    fn an_importer_at_api_4_lists_the_kinds_it_returns() {
        let m = Manifest::parse(
            br#"{"id":"a","name":"x","kind":"importer","api":4,"extensions":["tst"],"outputKinds":["type","image","layer","artboard"]}"#,
        )
        .unwrap();
        assert_eq!(m.output_kinds(), OutputKind::ALL);
        assert_eq!(serde_json::to_value(&m).unwrap()["outputKinds"], json!(["type", "image", "layer", "artboard"]));
        assert_eq!(m.permissions(), [Permission::ImportRead]);
        for none in [
            r#"{"id":"a","name":"x","kind":"importer","extensions":["tst"]}"#,
            r#"{"id":"a","name":"x","kind":"importer","api":4,"extensions":["tst"],"outputKinds":[]}"#,
            r#"{"id":"a","name":"x","kind":"importer","extensions":["tst"],"outputKinds":null}"#,
        ] {
            let m = Manifest::parse(none.as_bytes()).unwrap();
            assert!(m.output_kinds().is_empty(), "{none}");
            assert!(serde_json::to_value(&m).unwrap().get("outputKinds").is_none(), "{none}");
        }
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["tst"],"outputKinds":["type"]}"#, "`outputKinds` needs plug-in API level 4"),
            (r#"{"id":"a","name":"x","kind":"importer","api":2,"extensions":["tst"],"outputKinds":["layer"]}"#, "give `api` 4"),
            (r#"{"id":"a","name":"x","kind":"importer","api":3,"extensions":["tst"],"outputKinds":["image"]}"#, "give `api` 4"),
            (r#"{"id":"a","name":"x","kind":"filter","api":4,"outputKinds":["type"]}"#, "only an importer declares `outputKinds`"),
            (
                r#"{"id":"a","name":"x","kind":"exporter","api":4,"extensions":["tst"],"outputKinds":["image"]}"#,
                "only an importer declares `outputKinds`",
            ),
            (r#"{"id":"a","name":"x","kind":"importer","api":4,"extensions":["tst"],"outputKinds":["text"]}"#, "unknown kind `text`"),
            (r#"{"id":"a","name":"x","kind":"importer","api":4,"extensions":["tst"],"outputKinds":["image","image"]}"#, "lists `image` twice"),
            (r#"{"id":"a","name":"x","kind":"importer","api":4,"extensions":["tst"],"outputKinds":"type"}"#, "`outputKinds` must be a list"),
            (r#"{"id":"a","name":"x","kind":"importer","api":4,"extensions":["tst"],"outputKinds":[1]}"#, "`outputKinds` must be a list"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A filter at `api` 2 may ask for type, images and symbol instances (`inputs`), each kind once,
    /// with a `permissions` list holding `doc.read`, so installing it asks for approval. Left out
    /// or empty, it asks for none and isn't written back. Anything else is refused naming `inputs`.
    #[test]
    fn a_filter_at_api_2_lists_the_inputs_it_reads() {
        let m = Manifest::parse(
            br#"{"id":"org.example.inspect","name":"Inspect","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"inputs":["type","image","symbolInstance"]}"#,
        )
        .unwrap();
        assert_eq!(m.input_kinds(), InputKind::ALL);
        assert!(m.asks_permissions());
        assert_eq!(serde_json::to_value(&m).unwrap()["inputs"], json!(["type", "image", "symbolInstance"]));
        let some = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["doc.read"],"inputs":["image"]}"#).unwrap();
        assert_eq!(some.input_kinds(), [InputKind::Image]);
        assert!(some.asks_permissions());
        for none in [
            r#"{"id":"a","name":"x","kind":"filter"}"#,
            r#"{"id":"a","name":"x","kind":"filter","inputs":[]}"#,
            r#"{"id":"a","name":"x","kind":"filter","inputs":null}"#,
            r#"{"id":"a","name":"x","kind":"effect","inputs":[]}"#,
        ] {
            let m = Manifest::parse(none.as_bytes()).unwrap();
            assert!(m.input_kinds().is_empty(), "{none}");
            assert!(serde_json::to_value(&m).unwrap().get("inputs").is_none(), "{none}");
        }
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":["text"]}"#, "`inputs` names an unknown object kind `text`"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":["Type"]}"#, "unknown object kind `Type`"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":["image","image"]}"#, "`inputs` lists `image` twice"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":"type"}"#, "`inputs` must be a list"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":[1]}"#, "`inputs` must be a list"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":{"type":true}}"#, "`inputs` must be a list"),
            (r#"{"id":"a","name":"x","kind":"filter","inputs":["type"]}"#, "`inputs` needs `api` 2"),
            (r#"{"id":"a","name":"x","kind":"filter","api":1,"inputs":["type"]}"#, "`inputs` needs `api` 2"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["doc.write"],"inputs":["type"]}"#, "needs the permission `doc.read`"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"inputs":["type"]}"#, "`inputs` needs the permission `doc.read`"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":[],"inputs":["image"]}"#, "`inputs` needs the permission `doc.read`"),
            (r#"{"id":"a","name":"x","kind":"panel","api":10,"permissions":["ui.panel","doc.read"],"inputs":["type"]}"#, "`inputs` needs `api` 11"),
            (
                r#"{"id":"a","name":"x","kind":"panel","api":11,"permissions":["ui.panel"],"inputs":["type"]}"#,
                "`inputs` needs the permission `doc.read`",
            ),
            (r#"{"id":"a","name":"x","kind":"effect","api":2,"inputs":["type"]}"#, "only a filter or a panel declares `inputs`"),
            (
                r#"{"id":"a","name":"x","kind":"exporter","extensions":["plt"],"api":2,"inputs":["image"]}"#,
                "only a filter or a panel declares `inputs`",
            ),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
        let long = format!(r#"{{"id":"a","name":"x","kind":"filter","api":2,"inputs":[{}]}}"#, vec![r#""type""#; 1000].join(","));
        assert!(Manifest::parse(long.as_bytes()).unwrap_err().to_string().contains("twice"));
    }

    /// A filter at `api` 3 may change the kinds it reads that it lists in `writes`, each once, with
    /// `doc.read` and `doc.write`. Left out or empty, everything it reads stays read-only and the key
    /// isn't written back. Anything else is refused naming `writes`.
    #[test]
    fn a_filter_at_api_3_lists_the_kinds_it_writes() {
        let m = Manifest::parse(
            br#"{"id":"org.example.revise","name":"Revise","kind":"filter","api":3,"permissions":["doc.read","doc.write"],"inputs":["type","image","symbolInstance"],"writes":["type","image","symbolInstance"]}"#,
        )
        .unwrap();
        assert_eq!(m.write_kinds(), InputKind::ALL);
        assert_eq!(serde_json::to_value(&m).unwrap()["writes"], json!(["type", "image", "symbolInstance"]));
        let some = Manifest::parse(
            br#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read","doc.write"],"inputs":["image","type"],"writes":["image"]}"#,
        )
        .unwrap();
        assert_eq!((some.input_kinds(), some.write_kinds()), (vec![InputKind::Image, InputKind::Type], vec![InputKind::Image]));
        for none in [
            r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["doc.read"],"inputs":["type"]}"#,
            r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"inputs":["type"],"writes":[]}"#,
            r#"{"id":"a","name":"x","kind":"filter","writes":null}"#,
        ] {
            let m = Manifest::parse(none.as_bytes()).unwrap();
            assert!(m.write_kinds().is_empty(), "{none}");
            assert!(serde_json::to_value(&m).unwrap().get("writes").is_none(), "{none}");
        }
        let rw = r#""permissions":["doc.read","doc.write"]"#;
        for (bad, says) in [
            (
                format!(r#"{{"id":"a","name":"x","kind":"filter","api":3,{rw},"inputs":["type"],"writes":["text"]}}"#),
                "`writes` names an unknown object kind `text`",
            ),
            (
                format!(r#"{{"id":"a","name":"x","kind":"filter","api":3,{rw},"inputs":["type"],"writes":["type","type"]}}"#),
                "`writes` lists `type` twice",
            ),
            (
                format!(r#"{{"id":"a","name":"x","kind":"filter","api":3,{rw},"inputs":["type"],"writes":["image"]}}"#),
                "`writes` lists `image`, which `inputs` doesn't list",
            ),
            (format!(r#"{{"id":"a","name":"x","kind":"filter","api":3,{rw},"writes":["image"]}}"#), "which `inputs` doesn't list"),
            (format!(r#"{{"id":"a","name":"x","kind":"filter","api":3,{rw},"inputs":["type"],"writes":"type"}}"#), "`writes` must be a list"),
            (format!(r#"{{"id":"a","name":"x","kind":"filter","api":3,{rw},"inputs":["type"],"writes":[1]}}"#), "`writes` must be a list"),
            (format!(r#"{{"id":"a","name":"x","kind":"filter","api":2,{rw},"inputs":["type"],"writes":["type"]}}"#), "`writes` needs `api` 3"),
            (
                r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"inputs":["type"],"writes":["type"]}"#.into(),
                "`writes` needs the permission `doc.write`",
            ),
            (
                r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.write"],"inputs":["type"],"writes":["type"]}"#.into(),
                "`inputs` needs the permission `doc.read`",
            ),
            (r#"{"id":"a","name":"x","kind":"effect","api":3,"writes":["type"]}"#.into(), "only a filter declares `writes`"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A filter, or a live effect with commands, at `api` 3 may ask for parts of the document
    /// (`context`), each once, with a `permissions` list holding `doc.read`, so installing it asks
    /// for approval. Left out or empty, it asks for none and isn't written back. Anything else is
    /// refused naming `context`.
    #[test]
    fn a_level_3_plugin_lists_the_document_context_it_reads() {
        let m = Manifest::parse(
            br#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":["settings","artboards","layers","swatches"]}"#,
        )
        .unwrap();
        assert_eq!(m.context_sections(), ContextSection::ALL);
        assert!(m.asks_permissions());
        assert_eq!(serde_json::to_value(&m).unwrap()["context"], json!(["settings", "artboards", "layers", "swatches"]));
        let effect = br#"{"id":"a","name":"x","kind":"effect","api":3,"permissions":["doc.read","effect.render"],"context":["layers"],"commands":[{"id":"c","label":"C"}]}"#;
        assert_eq!(Manifest::parse(effect).unwrap().context_sections(), [ContextSection::Layers]);
        for none in [r#"{"id":"a","name":"x","kind":"filter","context":[]}"#, r#"{"id":"a","name":"x","kind":"filter","api":3,"context":null}"#] {
            let m = Manifest::parse(none.as_bytes()).unwrap();
            assert!(m.context_sections().is_empty(), "{none}");
            assert!(serde_json::to_value(&m).unwrap().get("context").is_none(), "{none}");
        }
        let list = "`context` must list distinct sections";
        let needs = "`context` is for a filter, or a live effect with `commands`, at `api` 3 or later with the permission `doc.read`";
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":["paths"]}"#, list),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":["Layers"]}"#, list),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":["layers","layers"]}"#, list),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":"layers"}"#, list),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":[1]}"#, list),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.read"],"context":{"layers":true}}"#, list),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["doc.read"],"context":["layers"]}"#, needs),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["doc.read"],"context":["layers"]}"#, needs),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"context":["layers"]}"#, needs),
            (r#"{"id":"a","name":"x","kind":"filter","api":3,"permissions":["doc.write"],"context":["layers"]}"#, needs),
            (r#"{"id":"a","name":"x","kind":"effect","api":3,"permissions":["doc.read","effect.render"],"context":["layers"]}"#, needs),
            (
                r#"{"id":"a","name":"x","kind":"exporter","extensions":["plt"],"api":3,"permissions":["doc.read","export.write"],"context":["layers"]}"#,
                needs,
            ),
            (r#"{"id":"a","name":"x","kind":"importer","extensions":["plt"],"api":3,"permissions":["import.read"],"context":["layers"]}"#, needs),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// A live effect at `api` 2 may declare `"paintOutput": true`, and only that value; any other
    /// kind or level, and `false`, `null` or another type, is refused naming the key. Without the
    /// key, at any level, the effect returns geometry only.
    #[test]
    fn only_a_level_2_live_effect_declares_paint_output() {
        let painted = Manifest::parse(br#"{"id":"org.example.tone","name":"Tone","kind":"effect","api":2,"paintOutput":true}"#).unwrap();
        assert!(painted.paint_output);
        assert_eq!(serde_json::to_value(&painted).unwrap()["paintOutput"], json!(true));
        let listed =
            Manifest::parse(br#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":true,"permissions":["doc.read","effect.render"]}"#)
                .unwrap();
        assert!(listed.paint_output);
        for plain in [r#"{"id":"a","name":"x","kind":"effect","api":2}"#, r#"{"id":"a","name":"x","kind":"effect"}"#] {
            let m = Manifest::parse(plain.as_bytes()).unwrap();
            assert!(!m.paint_output, "{plain}");
            assert!(serde_json::to_value(&m).unwrap().get("paintOutput").is_none(), "{plain}");
        }
        for bad in [
            r#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":false}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":null}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":1}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":"true"}"#,
            r#"{"id":"a","name":"x","kind":"effect","paintOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":1,"paintOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"filter","api":2,"paintOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"exporter","api":2,"extensions":["plt"],"paintOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":true,"permissions":["doc.read"]}"#,
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains("paintOutput") || e.contains("effect.render"), "{bad}: {e}");
        }
    }

    /// A live effect at `api` 3 that declares `paintOutput` may also declare
    /// `"appearanceOutput": true`, and only that value, with no permission beyond `doc.read` and `effect.render`;
    /// without `paintOutput`, below `api` 3, on another kind, or with `false`, `null` or another
    /// type, it is refused naming the key. Without the key, at `api` 3, the effect paints as at 2.
    #[test]
    fn manifest_accepts_api3_appearance_output_only_for_painted_effects() {
        let m = Manifest::parse(
            br#"{"id":"org.example.tone","name":"Tone","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"permissions":["doc.read","effect.render"]}"#,
        )
        .unwrap();
        assert!(m.paint_output && m.appearance_output);
        assert_eq!(serde_json::to_value(&m).unwrap()["appearanceOutput"], json!(true));
        let plain = Manifest::parse(br#"{"id":"a","name":"x","kind":"effect","api":3,"paintOutput":true}"#).unwrap();
        assert!(plain.paint_output && !plain.appearance_output);
        assert!(serde_json::to_value(&plain).unwrap().get("appearanceOutput").is_none());
        for bad in [
            r#"{"id":"a","name":"x","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":false}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":null}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":1}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":3,"appearanceOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":true,"appearanceOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"filter","api":3,"appearanceOutput":true}"#,
            r#"{"id":"a","name":"x","kind":"exporter","api":3,"extensions":["plt"],"appearanceOutput":true}"#,
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains("appearanceOutput"), "{bad}: {e}");
        }
    }

    #[test]
    fn commands_and_paint_output_may_both_be_declared_on_a_live_effect() {
        let m = Manifest::parse(br#"{"id":"a","name":"x","kind":"effect","api":2,"paintOutput":true,"commands":[{"id":"c","label":"C"}]}"#).unwrap();
        assert!(m.paint_output);
        assert_eq!(m.commands.len(), 1);
    }

    /// A filter or a live effect lists menu commands with their own parameters; a `menu` key is
    /// ignored at API level 1. A malformed entry, a bad or repeated id, a label that isn't printable and too many
    /// commands are refused, and the error names the command.
    #[test]
    fn commands_are_checked_and_errors_name_them() {
        let m = Manifest::parse(
            br#"{"id":"org.example.tidy","name":"Tidy","kind":"filter","commands":[
                {"id":"tidy_all","label":"Tidy All","menu":"File"},
                {"id":"grow","label":"Grow","params":{"mode":{"type":"bool"},"by":{"type":"number","min":0,"max":10,"default":2}}}]}"#,
        )
        .unwrap();
        assert_eq!(m.commands.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["tidy_all", "grow"]);
        let grow = m.command("grow").unwrap();
        assert_eq!(grow.params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["mode", "by"], "declaration order");
        let run = m.for_command(grow);
        assert_eq!((run.name.as_str(), run.id.as_str()), ("Grow", "org.example.tidy"));
        assert_eq!(Value::Object(run.resolve_params(&json!({"by": 50})).unwrap()), json!({"by": 10.0, "mode": false}));
        let written = serde_json::to_value(&m).unwrap();
        assert_eq!(written["commands"][1]["params"]["by"]["max"], json!(10.0));
        assert!(written["commands"][0].get("menu").is_none(), "a menu key is not kept");
        assert!(serde_json::to_value(Manifest::parse(br#"{"id":"a","name":"x","kind":"filter"}"#).unwrap()).unwrap().get("commands").is_none());
        let effect = Manifest::parse(br#"{"id":"a","name":"x","kind":"effect","commands":[{"id":"c","label":"C"}]}"#).unwrap();
        assert_eq!(effect.commands.len(), 1);
        let label = |l: &str| {
            Command {
                id: "c".into(),
                label: l.into(),
                params: Vec::new(),
                input_scope: None,
                place: None,
                context: Vec::new(),
                declared_menu: Vec::new(),
            }
            .shown_label()
        };
        assert_eq!(label("Flip\u{202E}txt.exe"), "Flip\\u{202E}txt.exe");

        let many: Vec<String> = (0..=MAX_COMMANDS).map(|i| format!(r#"{{"id":"c{i}","label":"C"}}"#)).collect();
        let too_many = format!(r#"{{"id":"a","name":"x","kind":"filter","commands":[{}]}}"#, many.join(","));
        for (bad, says) in [
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"ok","label":"A"},{"label":"B"}]}"#, "command [1]: missing field `id`"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"nolabel"}]}"#, "command `nolabel`: missing field `label`"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"Upper","label":"A"}]}"#, "command `Upper`: use an id"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"9lives","label":"A"}]}"#, "command `9lives`: use an id"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"a.b","label":"A"}]}"#, "command `a.b`: use an id"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"","label":"A"}]}"#, "command [0]: use an id"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":" "}]}"#, "command `x`: `label`"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":"a\nb"}]}"#, "command `x`: `label`"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":"A"},{"id":"x","label":"B"}]}"#, "command `x` is declared twice"),
            (
                r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":"A","params":{"r":{"type":"number","min":5,"max":1,"default":1}}}]}"#,
                "command `x`: parameter `r`: bad range",
            ),
            (
                r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":"A","params":{"id":{"type":"bool"}}}]}"#,
                "command `x`: invalid parameter",
            ),
            (
                r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":"A","params":{"r":{"type":"bool"},"r":{"type":"int"}}}]}"#,
                "command `x`: parameter `r` is declared twice",
            ),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[1]}"#, "command [0] must be an object with an `id` and a `label`"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":"A"},null]}"#, "command [1] must be an object"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[["x"]]}"#, "command [0] must be an object"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":1,"label":"A"}]}"#, "command [0]: `id` must be a string"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","label":true}]}"#, "command `x`: `label` must be a string"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":[{"id":"x","id":"y","label":"A"}]}"#, "command `x`: duplicate field `id`"),
            (
                r#"{"id":"a","name":"x","kind":"filter","commands":{"id":"x"}}"#,
                "`commands` must be a list of commands, each with an `id` and a `label`",
            ),
            (r#"{"id":"a","name":"x","kind":"filter","commands":"x"}"#, "`commands` must be a list of commands"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":7}"#, "`commands` must be a list of commands"),
            (r#"{"id":"a","name":"x","kind":"filter","commands":true}"#, "`commands` must be a list of commands"),
            (r#"{"id":"a","name":"x","kind":"exporter","extensions":["plt"],"commands":[{"id":"x","label":"A"}]}"#, "only a filter or a live effect"),
            (r#"{"id":"a","name":"x","kind":"filter","budget":"heavy","commands":[{"id":"x","label":"A"}]}"#, "heavy filter"),
            (too_many.as_str(), "at most 32 `commands`"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
            // The message is the manifest reader's own, with serde's place in the manifest once.
            assert!(!e.contains("invalid type") && !e.contains("expected") && e.matches(" at line ").count() <= 1, "{bad}: {e}");
        }
        let long_id = format!(r#"{{"id":"a","name":"x","kind":"filter","commands":[{{"id":"{}","label":"A"}}]}}"#, "c".repeat(MAX_COMMAND_ID + 1));
        assert!(Manifest::parse(long_id.as_bytes()).is_err());
        let hidden =
            Manifest::parse("{\"id\":\"a\",\"name\":\"x\",\"kind\":\"filter\",\"commands\":[{\"id\":\"x\u{202E}\",\"label\":\"A\"}]}".as_bytes());
        assert!(hidden.unwrap_err().to_string().contains("command `x\\u{202E}`"), "an id in an error is escaped");
    }

    /// At API level 2 a command's `menu` places it in one of [`MENU_PLACES`], after a named item or
    /// at the end; a menu outside them (File, Help, Window, Edit › Preferences) or a `menu` of the
    /// wrong shape is refused and the error names the command. At level 1 the key is ignored.
    #[test]
    fn a_command_menu_names_an_allowed_place() {
        let with = |api: u32, menu: &str| {
            format!(
                r#"{{"id":"org.example.low","name":"Low Area","api":{api},"kind":"filter","commands":[{{"id":"low","label":"Low Area Closed Paths","menu":{menu}}}]}}"#
            )
        };
        let m = Manifest::parse(with(2, r#"{"path":["Select"],"after":" Inverse "}"#).as_bytes()).unwrap();
        let c = &m.commands[0];
        assert_eq!(c.place, Some(MenuPlace { path: &["Select"], after: Some("Inverse".into()) }));
        assert_eq!(c.menu_label(&m.name), "Low Area Closed Paths (Low Area)", "a placed item names its plug-in");
        assert_eq!(serde_json::to_value(&m).unwrap()["commands"][0]["menu"], json!({"path": ["Select"], "after": "Inverse"}));
        let end = Manifest::parse(with(2, r#"{"path":["Select","Same"]}"#).as_bytes()).unwrap();
        assert_eq!(end.commands[0].place, Some(MenuPlace { path: &["Select", "Same"], after: None }));

        // API level 1 ignores the key, as hosts before it did: the command stays in the plug-in's submenu.
        for menu in [r#"{"path":["Select"]}"#, r#""File""#, r#"{"path":["File"]}"#, r#"{"path":["Select"]},"menu":{"path":["Edit"]}"#] {
            let old = Manifest::parse(with(1, menu).as_bytes()).unwrap();
            assert_eq!(old.commands[0].place, None, "{menu}");
            assert_eq!(old.commands[0].menu_label(&old.name), "Low Area Closed Paths");
        }

        let long = format!(r#"{{"path":["Select"],"after":"{}"}}"#, "x".repeat(65));
        let padded = format!(r#"{{"path":["Select"],"after":" {} "}}"#, "x".repeat(64));
        for (menu, says) in [
            (r#"{"path":["File"]}"#, "`menu.path` must be one of"),
            (r#"{"path":["Help"]}"#, "`menu.path` must be one of"),
            (r#"{"path":["Window"]}"#, "`menu.path` must be one of"),
            (r#"{"path":["VectorCraft"]}"#, "`menu.path` must be one of"),
            (r#"{"path":["Edit","Preferences"]}"#, "`menu.path` must be one of"),
            (r#"{"path":["Object","Plug-ins"]}"#, "`menu.path` must be one of"),
            (r#"{"path":["select"]}"#, "`menu.path` must be one of"),
            (r#"{"path":[]}"#, "`menu.path` must be one of"),
            (r#"{"path":"Select"}"#, "`menu.path` must be one of"),
            (r#"{"path":["Select",1]}"#, "`menu.path` must be one of"),
            (r#"{"after":"Inverse"}"#, "`menu.path` must be one of"),
            (r#""Select""#, "`menu` must be an object"),
            (r#"["Select"]"#, "`menu` must be an object"),
            (r#"{"path":["Select"],"before":"Inverse"}"#, "unknown key `before`"),
            (r#"{"path":["Select"],"after":3}"#, "`menu.after` must be a string"),
            (r#"{"path":["Select"],"after":null}"#, "`menu.after` must be a string"),
            (r#"{"path":["Select"],"after":"  "}"#, "`menu.after` must be 1-64 printable characters"),
            (r#"{"path":["Select"],"after":"In\u0007verse"}"#, "`menu.after` must be 1-64 printable characters"),
            (r#"{"path":["Select"],"after":"\nInverse\n"}"#, "`menu.after` must be 1-64 printable characters"),
            (long.as_str(), "`menu.after` must be 1-64 printable characters"),
            (padded.as_str(), "`menu.after` must be 1-64 printable characters"),
            (r#"{"path":["Select"]},"menu":{"path":["Edit"]}"#, "duplicate field `menu`"),
        ] {
            let e = Manifest::parse(with(2, menu).as_bytes()).unwrap_err().to_string();
            assert!(e.contains("command `low`") && e.contains(says), "{menu}: {e}");
        }
        let twice =
            r#"{"id":"a","name":"x","api":2,"kind":"filter","commands":[{"id":"x","label":"A","menu":{"path":["Edit"]},"menu":{"path":["Edit"]}}]}"#;
        assert!(Manifest::parse(twice.as_bytes()).unwrap_err().to_string().contains("duplicate field `menu`"));
    }

    /// At API level 2 a command's `menu.context` lists it in the canvas and Layers panel context
    /// menus, each with an optional `when` from a fixed list, with or without a `path`. A context
    /// entry of the wrong shape, an unknown menu or condition, `layerRow` on the canvas, a menu
    /// named twice and more than [`MAX_CONTEXT_COMMANDS`] commands in one menu are refused, and the
    /// error names the command and the key. At level 1 the key is ignored.
    #[test]
    fn a_command_menu_context_lists_it_in_context_menus() {
        let with = |api: u32, menu: &str| {
            format!(r#"{{"id":"org.example.t","name":"Tidy","api":{api},"kind":"filter","commands":[{{"id":"tidy","label":"Tidy","menu":{menu}}}]}}"#)
        };
        let m = Manifest::parse(with(2, r#"{"context":[{"menu":"canvas","when":"typeObject"},{"menu":"layers"}]}"#).as_bytes()).unwrap();
        let c = &m.commands[0];
        assert_eq!(c.place, None, "no other menu: it stays in its plug-in's submenu");
        assert_eq!(
            c.context,
            vec![
                ContextPlace { menu: ContextMenu::Canvas, when: Some(ContextWhen::TypeObject) },
                ContextPlace { menu: ContextMenu::Layers, when: None }
            ]
        );
        assert_eq!(c.menu_label(&m.name), "Tidy", "a context item is not renamed");
        assert_eq!(m.context_commands(ContextMenu::Layers).map(|(c, w)| (c.id.as_str(), w)).collect::<Vec<_>>(), [("tidy", None)]);
        let both = Manifest::parse(with(2, r#"{"path":["Select"],"context":[{"menu":"layers","when":"layerRow"}]}"#).as_bytes()).unwrap();
        assert_eq!(both.commands[0].place, Some(MenuPlace { path: &["Select"], after: None }));
        assert_eq!(both.commands[0].context, vec![ContextPlace { menu: ContextMenu::Layers, when: Some(ContextWhen::LayerRow) }]);
        // The manifest a plug-in's info gives carries the context menus, with or without a place.
        assert_eq!(
            serde_json::to_value(&both.commands[0]).unwrap()["menu"],
            json!({"path": ["Select"], "context": [{"menu": "layers", "when": "layerRow"}]})
        );
        assert_eq!(serde_json::to_value(c).unwrap()["menu"], json!({"context": [{"menu": "canvas", "when": "typeObject"}, {"menu": "layers"}]}));
        let plain = Manifest::parse(with(2, r#"{"context":[]}"#).as_bytes()).unwrap();
        assert!(serde_json::to_value(&plain.commands[0]).unwrap().get("menu").is_none(), "no place and no context menu: no `menu`");
        assert!(Manifest::parse(with(2, r#"{"context":[]}"#).as_bytes()).unwrap().commands[0].context.is_empty());
        assert!(Manifest::parse(with(1, r#"{"context":[{"menu":"sky"}]}"#).as_bytes()).unwrap().commands[0].context.is_empty(), "ignored at level 1");

        for (menu, says) in [
            (r#"{"context":"canvas"}"#, "`menu.context` must be a list"),
            (r#"{"context":["canvas"]}"#, "`menu.context[0]` must be an object"),
            (r#"{"context":[{"menu":"canvas","if":"selection"}]}"#, "unknown key `if`"),
            (r#"{"context":[{"menu":"Canvas"}]}"#, "`menu.context[0].menu` must be one of \"canvas\", \"layers\""),
            (r#"{"context":[{}]}"#, "`menu.context[0].menu` must be one of"),
            (r#"{"context":[{"menu":"layers"},{"menu":"canvas","when":"always"}]}"#, "`menu.context[1].when` must be one of"),
            (
                r#"{"context":[{"menu":"canvas","when":"layerRow"}]}"#,
                "`menu.context[0].when` must be one of \"selection\", \"oneObject\", \"typeObject\"",
            ),
            (r#"{"context":[{"menu":"canvas","when":1}]}"#, "`menu.context[0].when` must be one of"),
            (r#"{"context":[{"menu":"canvas"},{"menu":"canvas"}]}"#, "`menu.context` names \"canvas\" twice"),
            (r#"{"after":"Inverse","context":[{"menu":"canvas"}]}"#, "`menu.path` must be one of"),
            (r#"{"path":["File"],"context":[{"menu":"canvas"}]}"#, "`menu.path` must be one of"),
        ] {
            let e = Manifest::parse(with(2, menu).as_bytes()).unwrap_err().to_string();
            assert!(e.contains("command `tidy`") && e.contains(says), "{menu}: {e}");
        }

        let listed = |n: usize, menu: &str| {
            let commands: Vec<String> =
                (0..n).map(|i| format!(r#"{{"id":"c{i}","label":"C{i}","menu":{{"context":[{{"menu":"{menu}"}}]}}}}"#)).collect();
            format!(r#"{{"id":"a","name":"x","api":2,"kind":"filter","commands":[{}]}}"#, commands.join(","))
        };
        for menu in ["canvas", "layers"] {
            assert_eq!(
                Manifest::parse(listed(MAX_CONTEXT_COMMANDS, menu).as_bytes()).unwrap().context_commands(ContextMenu::Canvas).count(),
                if menu == "canvas" { MAX_CONTEXT_COMMANDS } else { 0 }
            );
            let e = Manifest::parse(listed(MAX_CONTEXT_COMMANDS + 1, menu).as_bytes()).unwrap_err().to_string();
            let past = format!("command `c{MAX_CONTEXT_COMMANDS}`");
            assert!(e.contains(&past) && e.contains("`menu.context`: a plug-in may put at most 8 commands in each context menu"), "{e}");
        }
    }

    #[test]
    fn strings_and_number_lists_resolve_like_the_other_types() {
        let m = Manifest::parse(
            br#"{"id":"org.example.text","name":"Text","kind":"filter","params":{
                "label":{"type":"string","default":"Rose","maxLength":8},
                "angles":{"type":"numberList","min":0,"max":360,"default":[45,135],"minItems":1,"maxItems":3},
                "free":{"type":"string"}}}"#,
        )
        .unwrap();
        assert_eq!(Value::Object(m.defaults()), json!({"label": "Rose", "angles": [45.0, 135.0], "free": ""}));
        let p = m.resolve_params(&json!({"label": "Sunflowers", "angles": [-10, 90, 400]})).unwrap();
        assert_eq!((&p["label"], &p["angles"]), (&json!("Sunflowe"), &json!([0.0, 90.0, 360.0])), "cut and clamped");
        for bad in [json!({"label": 3}), json!({"angles": []}), json!({"angles": [1, 2, 3, 4]}), json!({"angles": [1, "x"]}), json!({"angles": 5})] {
            assert!(m.resolve_params(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            m.params_doc(),
            r#"{label: string of at most 8 ("Rose"), angles: 1 to 3 numbers 0..360 ([45.0,135.0]), free: string of at most 256 ("")}"#
        );
    }

    /// A color's default and value may be a color object or a hex string; the plug-in always gets
    /// a color object, its components clamped. Without a default it is black.
    #[test]
    fn colors_resolve_to_color_objects() {
        let m = Manifest::parse(
            br##"{"id":"org.example.grid","name":"Grid","kind":"filter","params":{
                "line":{"type":"color","default":"#ff0000"},
                "ink":{"type":"color","default":{"model":"cmyk","c":1,"m":0,"y":0,"k":2}},
                "plain":{"type":"color"}}}"##,
        )
        .unwrap();
        assert_eq!(
            Value::Object(m.defaults()),
            json!({"line": {"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0},
                   "ink": {"model": "cmyk", "c": 1.0, "m": 0.0, "y": 0.0, "k": 1.0},
                   "plain": {"model": "rgb", "r": 0.0, "g": 0.0, "b": 0.0}})
        );
        let p = m.resolve_params(&json!({"line": "#0000ff", "ink": {"model": "gray", "k": 0.5}})).unwrap();
        assert_eq!(p["line"], json!({"model": "rgb", "r": 0.0, "g": 0.0, "b": 1.0}));
        assert_eq!(p["ink"], json!({"model": "gray", "k": 0.5}));
        for bad in [json!({"line": "not a color"}), json!({"line": 3}), json!({"line": {"model": "hsv", "h": 1}})] {
            assert!(m.resolve_params(&bad).is_err(), "{bad}");
        }
        assert!(m.params_doc().starts_with("{line: color object or hex (#ff0000)"));
        assert!(Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","params":{"c":{"type":"color","default":"nope"}}}"#).is_err());
    }

    /// A hex color is display sRGB: in a wide-gamut working RGB space it becomes the working RGB
    /// color that shows as that hex, read when used, while the manifest keeps the default as written.
    #[test]
    fn hex_colors_follow_the_working_rgb_space() {
        const CHILD: &str = "VECTORCRAFT_TEST_PLUGIN_COLOR_PROFILE";
        if std::env::var_os(CHILD).is_none() {
            // Color settings are process-wide: exercise this profile in a separate test process.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "manifest::tests::hex_colors_follow_the_working_rgb_space", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
                "isolated color profile test failed:\n{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        }
        use vectorcraft_color::{Color, cms};
        let m =
            Manifest::parse(br##"{"id":"org.example.grid","name":"Grid","kind":"filter","params":{"line":{"type":"color","default":"#3a7bd5"}}}"##)
                .unwrap();
        cms::set_active(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
        for c in [m.defaults()["line"].clone(), m.resolve_params(&json!({"line": "#3a7bd5"})).unwrap()["line"].clone()] {
            let c: Color = serde_json::from_value(c).unwrap();
            assert_ne!(c, Color::rgb8(0x3a, 0x7b, 0xd5), "converted into the working space");
            assert_eq!(c.to_hex(), "#3a7bd5", "shows as the hex given");
        }
        assert_eq!(serde_json::to_value(&m).unwrap()["params"]["line"]["default"], json!("#3a7bd5"), "kept as written");
        cms::set_active(&cms::ColorSettings::default()).unwrap();
    }

    #[test]
    fn up_to_256_parameters_with_at_most_64_outside_groups() {
        let manifest = |n: usize, grouped: usize| {
            let params: Vec<String> = (0..n)
                .map(|i| match i < grouped {
                    true => format!(r#""p{i}":{{"type":"bool","group":"G{}"}}"#, i % 4),
                    false => format!(r#""p{i}":{{"type":"bool"}}"#),
                })
                .collect();
            format!(r#"{{"id":"a","name":"x","kind":"filter","params":{{{}}}}}"#, params.join(","))
        };
        assert!(Manifest::parse(manifest(MAX_UNGROUPED, 0).as_bytes()).is_ok());
        assert!(Manifest::parse(manifest(MAX_UNGROUPED + 1, 0).as_bytes()).is_err(), "too many outside groups");
        let all = Manifest::parse(manifest(MAX_PARAMS, MAX_PARAMS - MAX_UNGROUPED).as_bytes()).unwrap();
        assert_eq!(all.params.len(), MAX_PARAMS);
        assert!(Manifest::parse(manifest(MAX_PARAMS + 1, MAX_PARAMS).as_bytes()).is_err(), "too many in all");
    }

    /// Any kind at `api` 2 that lists the permission `events` names the events it reacts to; an
    /// unknown or repeated name, a list without the permission or the permission without a list,
    /// and a list at `api` 1 are refused, and the error names the fault.
    #[test]
    fn events_are_listed_with_their_permission_at_api_2() {
        let m = Manifest::parse(
            br#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"],"events":["layer.changed","selection.changed"]}"#,
        )
        .unwrap();
        assert_eq!(m.event_kinds(), [Event::LayerChanged, Event::SelectionChanged]);
        assert!(m.reacts_to(Event::SelectionChanged) && !m.reacts_to(Event::DocumentSaved));
        assert_eq!(m.permissions(), [Permission::Events]);
        assert_eq!(serde_json::to_value(&m).unwrap()["events"], json!(["layer.changed", "selection.changed"]));
        let effect =
            br#"{"id":"a","name":"x","kind":"effect","api":2,"permissions":["doc.read","effect.render","events"],"events":["document.saved"]}"#;
        assert_eq!(Manifest::parse(effect).unwrap().event_kinds(), [Event::DocumentSaved]);
        let importer =
            br#"{"id":"a","name":"x","kind":"importer","api":2,"extensions":["q"],"permissions":["import.read","events"],"events":["document.opened"]}"#;
        assert!(Manifest::parse(importer).is_ok());
        let plain = Manifest::parse(br#"{"id":"a","name":"x","kind":"filter","events":null}"#).unwrap();
        assert!(plain.events.is_empty() && serde_json::to_value(&plain).unwrap().get("events").is_none());
        for (bad, says) in [
            (
                r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"],"events":["selection.change"]}"#,
                "unknown event `selection.change`",
            ),
            (
                r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"],"events":["layer.changed","layer.changed"]}"#,
                "lists `layer.changed` twice",
            ),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"events":["layer.changed"]}"#, "needs the permission `events`"),
            (
                r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["doc.read"],"events":["layer.changed"]}"#,
                "needs the permission `events`",
            ),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"]}"#, "needs the permission `events`"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"],"events":[]}"#, "needs the permission `events`"),
            (r#"{"id":"a","name":"x","kind":"filter","permissions":["events"],"events":["layer.changed"]}"#, "needs plug-in API level 2"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"],"events":"layer.changed"}"#, "must be a list"),
            (r#"{"id":"a","name":"x","kind":"filter","api":2,"permissions":["events"],"events":[1]}"#, "must be a list"),
        ] {
            let e = Manifest::parse(bad.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn rejects_bad_manifests() {
        for bad in [
            "",
            "[]",
            "not json",
            r#"{"id":"","name":"x","kind":"filter"}"#,
            r#"{"id":"a b","name":"x","kind":"filter"}"#,
            r#"{"id":"a","name":"","kind":"filter"}"#,
            r#"{"id":"a","name":"x","kind":"brush"}"#,
            r#"{"id":"a","name":"x"}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"r":{"type":"number","min":5,"max":1,"default":1}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"c":{"type":"choice","options":[]}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"__x":{"type":"bool"}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"preview":{"type":"bool"}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"a":{"type":"bool"},"a":{"type":"bool"}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":[1]}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"t":{"type":"string","maxLength":0}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"t":{"type":"string","default":"abc","maxLength":2}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"l":{"type":"numberList","min":1,"max":0}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"l":{"type":"numberList","min":0,"max":1,"maxItems":0}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"l":{"type":"numberList","min":0,"max":1,"maxItems":257}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"l":{"type":"numberList","min":0,"max":1,"minItems":2,"maxItems":1}}}"#,
            r#"{"id":"a","name":"x","kind":"filter","params":{"l":{"type":"numberList","min":0,"max":1,"minItems":2,"default":[1]}}}"#,
        ] {
            assert!(Manifest::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(Manifest::parse(&[0xff, 0xfe]).is_err());
        assert!(Manifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]).is_err());
    }
}
