//! The command registry. Ids follow Illustrator's menu structure.

pub mod actionset;
mod addons;
mod apiref;
pub(crate) mod appearance;
pub mod arrowheads;
mod artboardalign;
mod assets;
pub use assets::{ASSET_STEP, MeshExport, collects_art, export_file_names as asset_export_file_names, mesh_file_count};
pub mod actionstudio;
pub(crate) use vectorcraft_flatten::names::unique_name;
mod attributes;
pub mod bevels;
pub mod bookmarks;
pub mod bristle_strokes;
pub mod brushlib;
mod brushsym;
mod buildcmds;
pub mod clipboard;
mod colorcmds;
pub mod colormgmt;
pub mod colortheme;
pub mod comparefonts;
pub mod compositefonts;
mod compoundshape;
pub mod conceptvector;
pub(crate) mod connector;
pub(crate) mod create;
mod css;
mod cut;
pub mod cutjob;
pub(crate) mod dimension;
pub use dimension::{cmyk_ink as dimension_cmyk_ink, paint as dimension_option_paint};
pub(crate) mod distortcmds;
mod docinfo;
mod docmenu;
pub(crate) mod docsetup;
pub mod documentfonts;
mod draw2;
mod edit;
pub(crate) mod effectcmd;
/// Expand Appearance's error when no object expands because a geometry effect could not be applied in full, for integration tests.
#[doc(hidden)]
pub use effectcmd::EFFECT_INCOMPLETE as APPEARANCE_INCOMPLETE;
pub use effectcmd::read_texture_image;
/// The warning for bounds measured with clipping paths open, for integration tests.
#[doc(hidden)]
pub use rasterfx::OPENED_CLIP_FIT;
pub mod expand;
mod faces;
pub(crate) mod fileinfo;
pub mod fileio;
pub mod findfiles;
pub(crate) mod fitted_text;
pub mod flare;
pub mod flatten;
pub mod fontfiles;
pub mod fontfromart;
pub(crate) mod fonts;
pub(crate) mod freeform;
pub mod globaledit;
pub(crate) mod gradient;
pub mod gradpresets;
pub(crate) mod graph;
pub mod guide_grid;
mod halftone;
pub mod help;
pub mod importmatches;
mod info;
pub(crate) mod inline;
mod interactivity;
pub(crate) mod intertwine;
#[cfg(test)]
pub(crate) use intertwine::expand_intertwines;
pub mod kinsokusets;
pub(crate) mod layer;
mod layerpanel;
pub mod library;
pub mod linkfiles;
pub mod links;
mod live;
pub mod paired_pdf;
pub(crate) use live::MeshCreate;
pub(crate) mod maskedit;
pub(crate) mod menucmds;
pub mod mockup;
pub mod mojikumi_sets;
pub(crate) mod newart;
pub mod newdoc;
pub(crate) mod newtype;
mod object;
pub(crate) mod objects_on_path;
pub(crate) mod oncanvas;
mod opacitymask;
pub(crate) mod openfont;
mod overprint;
pub mod package;
#[cfg(not(target_arch = "wasm32"))]
pub mod packs;
mod paint;
mod panelcmds;
pub use panelcmds::FONT_REFLOW_SELECTION_WARNING;
pub(crate) use panelcmds::{follow_paste, font_reflow_selection, paste_place, restore_font_reflow_selection, story_frames_in};
pub mod params;
pub mod patch;
mod path;
pub use path::can_join_selection;
pub(crate) use path::{check_handle_move, forget_lost_points, repeat_neighbors};
pub(crate) mod pathops;
pub(crate) mod patterncmds;
pub mod patternlib;
pub mod pdfcmds;
pub mod perspgrid;
pub mod place;
pub mod plugin;
pub(crate) mod plugin_call;
pub mod plugin_files;
pub mod plugin_generated;
mod plugin_tooledit;
mod preflight;
pub mod prefscmds;
pub mod print;
pub(crate) mod printadvanced;
pub mod printpresets;
pub mod printtiling;
pub mod rasterfx;
mod recolor;
pub mod recovery;
pub(crate) mod relative_point;
pub(crate) mod repeater;
pub mod scripts;
pub(crate) mod select;
pub(crate) mod shaper;
pub mod shortcutset;
pub(crate) mod slices;
pub(crate) mod smooth;
pub mod spelling;
mod stroke;
mod style;
pub use style::styled_node;
pub mod stylelib;
pub(crate) mod svg_source;
mod svgfilter;
pub use svgfilter::MAX_IMPORT_BYTES as MAX_SVG_FILTER_IMPORT_BYTES;
pub mod materials;
mod swatch;
pub mod swatchlib;
pub(crate) mod symboledit;
pub mod symbollib;
pub(crate) mod tabs;
pub(crate) mod tags;
mod textedit;

pub use textedit::effective_kerning;
pub(crate) use textedit::selection_scope;
mod retype;
mod stepandrepeat;
pub mod textstyles;
pub(crate) mod textwrap;
pub use textwrap::{KEPT_SHAPES, NOT_WRAPPED_AGAIN};
mod textwrap_results;
pub(crate) mod threads;
pub(crate) mod tile_fit;
pub mod toast;
pub mod type_selection;
pub(crate) mod typecmd;
pub(crate) mod typemenu;
pub(crate) mod typepath;
mod unused;
mod variablecmds;
pub(crate) use variablecmds::csv_escape;
pub mod find_replace_art;
pub mod search_replace;
pub(crate) mod views;
pub mod wand;
pub mod webexport;
mod wireframe;
mod xform;

use craft_geom::{Affine, Point};
use serde::Serialize;
use serde_json::Value;
use vectorcraft_color::Color;
pub(crate) use vectorcraft_color::value::hex_with_alpha;
pub use vectorcraft_color::value::{color_is_finite, color_value, stored_color_value};
pub(crate) use vectorcraft_doc::owns_members_appearance;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
pub(crate) use vectorcraft_engine_base::{bad, str_param};

use crate::{EngineError, Result, Session};

pub type Run = fn(&mut Session, &Value) -> Result<Value>;
pub type Enabled = fn(&Session) -> std::result::Result<(), String>;

/// Metadata + implementation for one command.
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Menu placement, e.g. `["Object", "Arrange"]`. Empty = not in menus.
    pub menu: &'static [&'static str],
    /// Default shortcut (`Cmd+Shift+]`), mapped per platform by the UI.
    pub shortcut: Option<&'static str>,
    /// Human/agent-readable parameter description.
    pub params: &'static str,
    pub enabled: Enabled,
    pub run: Run,
    /// Record in the journal (false for queries and selection-only helpers).
    pub journal: bool,
    /// The parameters' schema: [`Session::execute`] checks the params against it before the
    /// command runs, and `params` is the text it writes ([`crate::schemas`]).
    pub schema: Option<&'static vectorcraft_apischema::ParamSchema>,
}

/// Serializable command metadata.
#[derive(Clone, Debug, Serialize)]
pub struct CommandInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub menu: Vec<&'static str>,
    pub shortcut: Option<&'static str>,
    pub params: &'static str,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    /// The parameters' schema as a JSON Schema 2020-12 object schema, for a command that has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// The same schema in the form an MCP tool's `inputSchema` takes ([`input_schema`]).
    #[serde(rename = "inputSchema", skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Value>,
}

/// Narrows a serialized command catalogue: `filter` (or `query`) on the
/// id, label and menu path, `menu` on the menu path, `enabledOnly`, and `brief` (no `params`
/// text, `schema` or `inputSchema`: the full catalogue is too large for many clients, #2173).
pub fn filter_command_catalog(all: Value, a: &Value) -> Value {
    let text = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_lowercase).filter(|s| !s.is_empty());
    let needle = text("filter").or_else(|| text("query"));
    let in_menu = text("menu");
    let enabled_only = a.get("enabledOnly").and_then(Value::as_bool).unwrap_or(false);
    let brief = a.get("brief").and_then(Value::as_bool).unwrap_or(false);
    if needle.is_none() && in_menu.is_none() && !enabled_only && !brief {
        return all;
    }
    let Value::Array(list) = all else { return all };
    let menu_path = |c: &Value, sep: &str| {
        c.get("menu")
            .and_then(Value::as_array)
            .map(|m| m.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(sep))
            .unwrap_or_default()
            .to_lowercase()
    };
    let hit = |c: &Value| {
        if enabled_only && c.get("enabled").and_then(Value::as_bool) == Some(false) {
            return false;
        }
        if let Some(m) = &in_menu
            && !menu_path(c, " > ").contains(m.as_str())
        {
            return false;
        }
        let Some(n) = &needle else { return true };
        let field = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_lowercase();
        field("id").contains(n.as_str()) || field("label").contains(n.as_str()) || menu_path(c, " ").contains(n.as_str())
    };
    Value::Array(
        list.into_iter()
            .filter(hit)
            .map(|mut c| {
                if brief && let Some(o) = c.as_object_mut() {
                    for key in ["params", "schema", "inputSchema"] {
                        o.remove(key);
                    }
                }
                c
            })
            .collect(),
    )
}

/// `schema` as an MCP tool input schema: the root `type` is `"object"`, since the arguments are
/// always an object, and every other keyword is kept. The root of [`CommandInfo::schema`] also
/// takes null when no parameter is required.
pub(crate) fn input_schema(schema: &Value) -> Value {
    let mut o = schema.clone();
    if let Some(map) = o.as_object_mut() {
        map.insert("type".into(), "object".into());
    }
    o
}

impl CommandSpec {
    /// Whether menus, controls and the command catalog offer the command, else why not: its [`Self::enabled`] check,
    /// and for Ungroup and Release Clipping Mask also an object in the selection that they act on with default
    /// parameters. [`Session::execute`] asks `enabled` alone, since its caller can pass `ids` or `includeClipGroups`.
    pub fn offered(&self, s: &Session) -> std::result::Result<(), String> {
        (self.enabled)(s)?;
        match self.id {
            "object.ungroup" => object::can_ungroup_selection(s),
            "object.clippingMask.release" => object::can_release_clipping_selection(s),
            _ => Ok(()),
        }
    }

    /// The command's metadata, enabled while it is [`Self::offered`].
    pub fn info(&self, s: &Session) -> CommandInfo {
        let e = self.offered(s);
        let schema = self.schema.map(vectorcraft_apischema::ParamSchema::to_json);
        CommandInfo {
            id: self.id,
            label: self.label,
            menu: self.menu.to_vec(),
            shortcut: self.shortcut,
            params: self.params,
            enabled: e.is_ok(),
            disabled_reason: e.err(),
            input_schema: schema.as_ref().map(input_schema),
            schema,
        }
    }
}

// ---------- enablement predicates ----------

pub fn always(_: &Session) -> std::result::Result<(), String> {
    Ok(())
}
pub fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}
pub fn has_selection(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.selection.is_empty() { Err("nothing selected".into()) } else { Ok(()) }
}
/// A path is selected, or inside a selected group or compound path: Object › Path's items that
/// work on paths (not on text, images or other objects alone).
pub fn has_selected_path(s: &Session) -> std::result::Result<(), String> {
    has_selected_path_where(s, holds_path)
}
/// [`has_selected_path`] for commands that take a selected or explicitly named compound path
/// member on its own.
pub fn has_selected_path_itself(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    if st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).any(holds_path) { Ok(()) } else { Err("select a path".into()) }
}
/// `n` is a path that is no guide, or holds one. It stops at the first path: menus ask this every
/// frame, and a selected group can hold many.
fn holds_path(n: &vectorcraft_doc::Node) -> bool {
    matches!(n.kind, vectorcraft_doc::NodeKind::Path { guide: false, .. }) || n.children().is_some_and(|c| c.iter().any(|c| holds_path(c)))
}
/// Objects or ruler guides are selected, or the Artboard tool is chosen (what Copy and Cut take).
pub fn has_selection_guides_or_artboard_tool(s: &Session) -> std::result::Result<(), String> {
    if s.tool_id() == "artboard" { has_doc(s) } else { has_selection_or_guides(s) }
}
/// Objects or ruler guides are selected (what Delete and the arrow keys act on).
pub fn has_selection_or_guides(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.selection.has_objects_or_guides() { Ok(()) } else { Err("nothing selected".into()) }
}
pub fn has_anchors(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.selection.anchors.values().all(|a| a.is_empty()) { Err("no anchor points selected".into()) } else { Ok(()) }
}
pub fn has_multi(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.selection.len() < 2 { Err("select at least two objects".into()) } else { Ok(()) }
}
/// `holds` is true for a selected object, or for the compound path that it is a member of: the commands
/// with these checks change a compound path as one object. Else the reason is "select a path".
pub(crate) fn has_selected_path_where(s: &Session, holds: fn(&Node) -> bool) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let mut checked_compounds = std::collections::HashSet::new();
    let counts = |id: &NodeId| {
        let Some(n) = st.doc.node(*id) else { return false };
        let compound = if matches!(n.kind, NodeKind::Compound { .. }) {
            Some(n)
        } else {
            if holds(n) {
                return true;
            }
            st.doc.parent_of(*id).and_then(|id| st.doc.node(id)).filter(|parent| matches!(parent.kind, NodeKind::Compound { .. }))
        };
        compound.is_some_and(|n| checked_compounds.insert(n.id) && holds(n))
    };
    if st.selection.objects.iter().any(counts) { Ok(()) } else { Err("select a path".into()) }
}

/// A path or a guide path is selected, or inside a selected group or compound path: commands that
/// also take the outline of a guide.
pub fn has_selected_path_or_guide(s: &Session) -> std::result::Result<(), String> {
    fn holds_path(n: &vectorcraft_doc::Node) -> bool {
        matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }) || n.children().is_some_and(|c| c.iter().any(|c| holds_path(c)))
    }
    has_selected_path_where(s, holds_path)
}
/// A compound path, or a path that is neither a guide nor a clipping path, is selected or inside
/// a selected group: the cutting commands and Make Fold Line.
pub fn has_selected_drawn_path(s: &Session) -> std::result::Result<(), String> {
    fn holds_drawn_path(n: &vectorcraft_doc::Node) -> bool {
        use vectorcraft_doc::NodeKind;
        match &n.kind {
            NodeKind::Path { guide, clipping, .. } => !guide && !clipping,
            NodeKind::Compound { .. } => true,
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| holds_drawn_path(c)),
            _ => false,
        }
    }
    has_selected_path_where(s, holds_drawn_path)
}
/// The outermost selected objects in paint order, for commands that act on whole objects.
/// Returns an empty list when there is no document, no selection, or a selected part of a dynamic symbol instance.
pub fn selected_root_ids(s: &Session) -> Vec<NodeId> {
    edit::selected_roots(s).unwrap_or_default()
}
/// The isolated group, layer or object in isolation mode. Pattern editing mode, opacity mask
/// editing and symbol editing mode isolate their own layer, which does not count here; an object
/// isolated inside them counts.
pub(crate) fn ordinary_isolation(st: &crate::DocState) -> Option<vectorcraft_doc::NodeId> {
    vectorcraft_tools::ordinary_isolation(&st.doc, st.isolation)
}
/// Objects are selected ([`has_selection`]), and in isolation mode ([`ordinary_isolation`]) at
/// least one of them is inside the isolated object: Object › Lock's and Object › Hide's items.
pub fn has_selected_member(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    let Some(root) = ordinary_isolation(st) else { return has_selection(s) };
    if st.selection.objects.iter().any(|id| inside_isolation(&st.doc, root, *id)) { Ok(()) } else { Err("nothing selected".into()) }
}
/// [`has_selected_member`], or a ruler guide is selected outside isolation mode: Object › Lock ›
/// Selection and Object › Hide › Selection.
pub fn has_selected_member_or_guide(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if ordinary_isolation(st).is_none() && !st.selection.guides.is_empty() { Ok(()) } else { has_selected_member(s) }
}
/// Whether `id` lies inside the isolated object `root` (the root itself does not).
pub(crate) fn inside_isolation(d: &vectorcraft_doc::Document, root: vectorcraft_doc::NodeId, id: vectorcraft_doc::NodeId) -> bool {
    id != root && d.ancestry(id).is_some_and(|a| a.contains(&root))
}
pub fn can_undo(s: &Session) -> std::result::Result<(), String> {
    s.active().filter(|d| !d.history.undo.is_empty()).map(|_| ()).ok_or_else(|| "nothing to undo".into())
}
pub fn can_redo(s: &Session) -> std::result::Result<(), String> {
    s.active().filter(|d| !d.history.redo.is_empty()).map(|_| ()).ok_or_else(|| "nothing to redo".into())
}
/// The active document has a step to undo or to redo (Clear History).
pub fn can_clear_history(s: &Session) -> std::result::Result<(), String> {
    s.active().filter(|d| !d.history.undo.is_empty() || !d.history.redo.is_empty()).map(|_| ()).ok_or_else(|| "no history to clear".into())
}
pub fn has_clipboard(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.clipboard.is_empty() { Err("clipboard is empty".into()) } else { Ok(()) }
}

macro_rules! cmd {
    ($id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr) => {
        $crate::cmd::CommandSpec { id: $id, label: $label, menu: &[$($m),*], shortcut: $sc, params: $params, enabled: $en, run: $run, journal: true, schema: None }
    };
    (query $id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr) => {
        $crate::cmd::CommandSpec { id: $id, label: $label, menu: &[$($m),*], shortcut: $sc, params: $params, enabled: $en, run: $run, journal: false, schema: None }
    };
    // With a parameter schema: `schema: &SCHEMA` after the run function.
    ($id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr, schema: $schema:expr) => {
        $crate::cmd::CommandSpec { schema: Some($schema), ..$crate::cmd::cmd!($id, $label, [$($m),*], $sc, $params, $en, $run) }
    };
    (query $id:literal, $label:literal, [$($m:literal),*], $sc:expr, $params:literal, $en:expr, $run:expr, schema: $schema:expr) => {
        $crate::cmd::CommandSpec { schema: Some($schema), ..$crate::cmd::cmd!(query $id, $label, [$($m),*], $sc, $params, $en, $run) }
    };
}
pub(crate) use cmd;

pub fn command_specs() -> &'static [CommandSpec] {
    static SPECS: std::sync::OnceLock<Vec<CommandSpec>> = std::sync::OnceLock::new();
    SPECS.get_or_init(|| {
        let mut v = Vec::new();
        v.extend(edit::specs());
        v.extend(bookmarks::specs());
        v.extend(actionstudio::specs());
        v.extend(patch::specs());
        v.extend(clipboard::specs());
        v.extend(recolor::specs());
        v.extend(fileio::specs());
        v.extend(fontfromart::specs());
        v.extend(create::specs());
        v.extend(dimension::specs());
        v.extend(object::specs());
        v.extend(path::specs());
        v.extend(select::specs());
        v.extend(globaledit::specs());
        v.extend(find_replace_art::specs());
        v.extend(search_replace::specs());
        v.extend(wand::specs());
        v.extend(paint::specs());
        // Split out of `paint` (M3.8); kept next to it so lists in registry order (the command
        // palette, `engine.commands`) show them where they always were.
        v.extend(stroke::specs());
        v.extend(arrowheads::specs());
        v.extend(appearance::specs());
        v.extend(style::specs());
        v.extend(swatch::specs());
        v.extend(gradient::specs());
        v.extend(gradpresets::specs());
        v.extend(opacitymask::specs());
        v.extend(layer::specs());
        v.extend(layerpanel::specs());
        v.extend(draw2::specs());
        v.extend(xform::specs());
        v.extend(stepandrepeat::specs());
        v.extend(effectcmd::specs());
        v.extend(bevels::specs());
        v.extend(wireframe::specs());
        v.extend(pathops::specs());
        v.extend(compoundshape::specs());
        v.extend(typecmd::specs());
        v.extend(retype::specs());
        v.extend(retype::fonts::specs());
        v.extend(retype::scan::specs());
        v.extend(retype::similar::specs());
        v.extend(menucmds::specs());
        v.extend(live::specs());
        v.extend(colorcmds::specs());
        v.extend(colormgmt::specs());
        v.extend(connector::specs());
        v.extend(typemenu::specs());
        v.extend(textedit::specs());
        v.extend(newtype::specs());
        v.extend(inline::specs());
        v.extend(textstyles::specs());
        v.extend(fonts::specs());
        v.extend(comparefonts::specs());
        v.extend(compositefonts::specs());
        v.extend(kinsokusets::specs());
        v.extend(mojikumi_sets::specs());
        v.extend(fontfiles::specs());
        v.extend(documentfonts::specs());
        v.extend(help::specs());
        v.extend(toast::specs());
        v.extend(threads::specs());
        v.extend(textwrap::specs());
        v.extend(graph::specs());
        v.extend(rasterfx::specs());
        v.extend(views::specs());
        v.extend(maskedit::specs());
        v.extend(tabs::specs());
        v.extend(docmenu::specs());
        v.extend(variablecmds::specs());
        v.extend(docinfo::specs());
        v.extend(info::specs());
        v.extend(panelcmds::specs());
        v.extend(artboardalign::specs());
        v.extend(buildcmds::specs());
        v.extend(conceptvector::specs());
        v.extend(shaper::specs());
        v.extend(brushsym::specs());
        v.extend(patterncmds::specs());
        v.extend(repeater::specs());
        v.extend(intertwine::specs());
        v.extend(objects_on_path::specs());
        v.extend(mockup::specs());
        v.extend(fitted_text::specs());
        v.extend(prefscmds::specs());
        v.extend(distortcmds::specs());
        v.extend(paint::proxy_specs());
        v.extend(overprint::specs());
        v.extend(swatchlib::specs());
        v.extend(materials::specs());
        v.extend(freeform::specs());
        v.extend(flatten::specs());
        v.extend(stylelib::specs());
        v.extend(symbollib::specs());
        v.extend(brushlib::specs());
        v.extend(unused::specs());
        v.extend(library::specs());
        v.extend(expand::specs());
        v.extend(attributes::specs());
        v.extend(tags::specs());
        v.extend(interactivity::specs());
        v.extend(spelling::specs());
        // Language packs need a font store, which the web build has none of.
        #[cfg(not(target_arch = "wasm32"))]
        v.extend(packs::specs());
        // Installed fonts need one too.
        #[cfg(not(target_arch = "wasm32"))]
        v.extend(crate::font_install::specs());
        v.extend(svgfilter::specs());
        v.extend(svg_source::specs());
        v.extend(newart::specs());
        v.extend(colortheme::specs());
        v.extend(fileio::pdf::specs());
        v.extend(docsetup::specs());
        v.extend(newdoc::specs());
        v.extend(place::specs());
        v.extend(links::specs());
        v.extend(linkfiles::specs());
        v.extend(pdfcmds::specs());
        v.extend(fileio::dxf::specs());
        v.extend(fileio::eps::specs());
        v.extend(package::specs());
        v.extend(slices::specs());
        v.extend(print::specs());
        v.extend(preflight::specs());
        v.extend(recovery::specs());
        v.extend(fileio::dxfimport::specs());
        v.extend(webexport::specs());
        v.extend(assets::specs());
        v.extend(css::specs());
        v.extend(printpresets::specs());
        v.extend(printtiling::specs());
        v.extend(plugin::specs());
        v.extend(plugin_generated::specs());
        v.extend(plugin_tooledit::specs());
        v.extend(scripts::specs());
        v.extend(cut::specs());
        v.extend(cutjob::specs());
        v.extend(paired_pdf::specs());
        v.extend(halftone::specs());
        v.extend(perspgrid::specs());
        v.extend(guide_grid::specs());
        v.extend(shortcutset::specs());
        v.extend(actionset::specs());
        v.extend(importmatches::specs());
        v.extend(addons::specs());
        // Last, so the reference it writes ends with its own section.
        v.extend(apiref::specs());
        v
    })
}

/// The command `id`: a built-in one, or a command an installed plug-in adds
/// ([`plugin::command_specs`]).
pub fn find_command(id: &str) -> Option<&'static CommandSpec> {
    static INDEX: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static CommandSpec>> = std::sync::OnceLock::new();
    INDEX.get_or_init(|| index_by_id(command_specs())).get(id).copied().or_else(|| plugin::find_spec(id))
}

/// `specs` by id. An id that more than one spec has names the first of them, as a search of
/// `specs` in order finds.
pub(crate) fn index_by_id(specs: &[CommandSpec]) -> std::collections::HashMap<&'static str, &CommandSpec> {
    let mut index = std::collections::HashMap::with_capacity(specs.len());
    for spec in specs {
        index.entry(spec.id).or_insert(spec);
    }
    index
}

#[cfg(test)]
thread_local! {
    /// Tests: makes the next run of the command with this id panic.
    pub(crate) static PANIC_IN: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Runs command `spec`'s implementation with `p`. A plug-in command's runs the plug-in
/// ([`plugin::run_command`]), which needs the command's id.
pub(crate) fn run_spec(s: &mut Session, spec: &CommandSpec, p: &Value) -> Result<Value> {
    #[cfg(test)]
    if PANIC_IN.get() == Some(spec.id) {
        PANIC_IN.set(None);
        panic!("{} panicked", spec.id);
    }
    if matches!(spec.id, "shape.rectangle" | "shape.ellipse" | "shape.polygon" | "shape.star" | "path.create") {
        return create::on_layer(s, p, spec.id, |s| (spec.run)(s, p));
    }
    if crate::DRAWS_NEW_ART.contains(&spec.id) {
        return create::unselected_if_asked(s, p, spec.id, |s| (spec.run)(s, p));
    }
    if matches!(spec.id, "paint.setFill" | "paint.setStroke" | "stroke.set") {
        return paint::object_only(s, p, spec.id, |s| (spec.run)(s, p));
    }
    if plugin::is_command_id(spec.id) { plugin::run_command(s, spec.id, p) } else { (spec.run)(s, p) }
}

/// [`run_spec`] for a command run outside [`Session::execute`]: with params checked against the
/// command's schema, and the defaults of omitted values filled in, as `execute` does
/// ([`crate::schemas::check`]).
pub(crate) fn run_checked(s: &mut Session, spec: &CommandSpec, p: &Value) -> Result<Value> {
    let checked = crate::schemas::check(spec, p, s.replaying())?;
    run_spec(s, spec, checked.as_ref().unwrap_or(p))
}

// ---------- param helpers ----------

/// Reads the params of a recorded step as playing it does, with a null as an omitted value.
pub use vectorcraft_engine_base::params::reading_saved_step;
pub(crate) use vectorcraft_engine_base::params::{
    at_least, f64_req, finite_numbers, in_range, list_param, number_at_least, number_in, number_or, param_in, recorded_number_or, recorded_switch_or,
    recorded_text, recorded_texts, switch_or, text_or_null, text_param, texts_param, trimmed_param,
};
use vectorcraft_engine_base::params::{given, is_reading_saved_step};

/// The param that a recorded step has when the command kept a size past its limit because the frame or the artboard
/// had that size already.
pub(crate) const KEEP_OWN_SIZE: &str = "keepOwnSize";

/// Whether an existing frame or artboard size can be given back outside its range.
/// [`KEEP_OWN_SIZE`] defaults to true for live calls and false for saved steps.
/// A saved step uses the nearest limit unless it keeps the existing size.
pub(crate) fn keeps_own_size(p: &Value, cmd: &str) -> Result<bool> {
    switch_or(p, KEEP_OWN_SIZE, !is_reading_saved_step(), cmd)
}

/// The values `p` gives for `keys`, as params for another command: a key `p` leaves out stays out,
/// so the other command takes its default.
pub(crate) fn passed_on(p: &Value, keys: &[&str]) -> Value {
    Value::Object(keys.iter().filter_map(|k| Some((k.to_string(), p.get(*k)?.clone()))).collect())
}

/// The number `p` gives for `key`, or `default` for anything else: for params that the command has checked
/// ([`check_numbers`]) and for values it made itself. A command reads its own params with [`number_or`], or with
/// [`recorded_number_or`] when it didn't refuse other values before.
pub(crate) fn f64_or(p: &Value, key: &str, default: f64) -> f64 {
    p.get(key).and_then(Value::as_f64).unwrap_or(default)
}
/// The whole number of 0 or more that `p` gives for `key`. A missing key or null is "missing integer
/// `{key}`"; any other value, such as `"3"`, `2.5`, `-1` or `true`, is "`{key}` must be a whole
/// number", as [`object_param`] words it.
pub(crate) fn u64_req(p: &Value, key: &str, cmd: &str) -> Result<u64> {
    match p.get(key) {
        None | Some(Value::Null) => Err(bad(cmd, format!("missing integer `{key}`"))),
        Some(v) => v.as_u64().ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number"))),
    }
}
/// Error unless each of `keys` that `p` gives is a number, as [`number_or`] reads them: an
/// optional number read with [`f64_or`] would otherwise fall back to its default for a string such as
/// `"60 mm"` (#1952).
pub(crate) fn check_numbers(p: &Value, keys: &[&str], cmd: &str) -> Result<()> {
    for key in keys {
        number_or(p, key, 0.0, cmd)?;
    }
    Ok(())
}
/// The true or false `p` gives for `key`, or `default` for anything else: for params that the command has checked
/// ([`check_switches`]) and for values it made itself. A command reads its own params with [`switch_or`], or with
/// [`recorded_switch_or`] when it didn't refuse other values before.
pub(crate) fn bool_or(p: &Value, key: &str, default: bool) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(default)
}
/// Error unless each of `keys` that `p` gives is true or false, as [`switch_or`] reads them.
pub(crate) fn check_switches(p: &Value, keys: &[&str], cmd: &str) -> Result<()> {
    for key in keys {
        switch_or(p, key, false, cmd)?;
    }
    Ok(())
}
pub(crate) fn id_param(p: &Value, key: &str) -> Option<NodeId> {
    p.get(key).and_then(Value::as_u64).map(NodeId)
}
/// The object ids `p` gives for `key`, or `None` when `p` leaves it out. A value that is not an
/// array (null included), or an entry that is not a non-negative integer, is an error with the
/// message [`checked_ids_param`] gives, so no entry is dropped. Whether each id names an object is
/// left to the caller.
pub(crate) fn ids_param(p: &Value, key: &str, cmd: &str) -> Result<Option<Vec<NodeId>>> {
    let values = match given(p, key) {
        None => return Ok(None),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad(cmd, format!("{key} must be an array of non-negative integer object ids"))),
    };
    values.iter().enumerate().map(|(index, value)| id_entry(value, key, index, cmd)).collect::<Result<Vec<_>>>().map(Some)
}
/// Entry `index` (from 0) of the `key` list as an object id: anything but a non-negative integer is
/// an error naming the key, the entry and its value.
fn id_entry(value: &Value, key: &str, index: usize, cmd: &str) -> Result<NodeId> {
    value.as_u64().map(NodeId).ok_or_else(|| bad(cmd, format!("`{key}` entry {index} is {value}, not a non-negative integer object id")))
}
/// The objects `p` gives `command`: its `ids`, else its `id` as `ids` of one (as [`targets`] reads
/// them), each checked ([`checked_id`]): a malformed one, or one naming no object, is an error,
/// never the selection. `None` when it gives neither; a null `ids` or `id` is an error.
pub(crate) fn given_objects(s: &Session, p: &Value, command: &str) -> Result<Option<Vec<NodeId>>> {
    given_nodes(s, p, command, false)
}
/// The nodes `p` gives `command`, as [`given_objects`] reads them; ruler guide nodes are taken
/// too when `guides`, else refused.
pub(crate) fn given_nodes(s: &Session, p: &Value, command: &str, guides: bool) -> Result<Option<Vec<NodeId>>> {
    if given(p, "ids").is_some() {
        return checked_nodes_param(s, p, "ids", command, guides).map(Some);
    }
    match given(p, "id") {
        None => Ok(None),
        // A step reference a batch couldn't resolve, as `targets` reports it, under the command.
        Some(Value::String(r)) if r.starts_with('$') => {
            Err(bad(command, format!("`id` is the step reference {r:?}, which only `run` and `command_batch` resolve")))
        }
        Some(v) => Ok(Some(vec![checked_node(s, v, command, guides)?])),
    }
}
/// The objects `p` gives `command`, as [`given_objects`] reads them, checked only for their form:
/// for a command that looks its objects up itself, outside the document's layers too.
pub(crate) fn given_object_ids(p: &Value, command: &str) -> Result<Option<Vec<NodeId>>> {
    if given(p, "ids").is_some() {
        return ids_param(p, "ids", command);
    }
    match given(p, "id") {
        None => Ok(None),
        Some(Value::String(r)) if r.starts_with('$') => {
            Err(bad(command, format!("`id` is the step reference {r:?}, which only `run` and `command_batch` resolve")))
        }
        Some(v) => {
            let id = v.as_u64().map(NodeId).ok_or_else(|| bad(command, format!("invalid object id {v}: expected a non-negative integer")))?;
            Ok(Some(vec![id]))
        }
    }
}
/// `v` as an index, a count or a byte offset: past `usize::MAX` reads as `usize::MAX`, past the end of any list.
pub(crate) fn index(v: u64) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}
/// The whole number of 0 or more that `p` gives for `key`, read with [`index`], or `None` when `p`
/// leaves it out. Any other value, such as null, `"3"`, `2.5`, `-1` or `true`, is an error under
/// `cmd`: "`{key}` must be a whole number".
pub(crate) fn index_opt(p: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    match given(p, key) {
        None => Ok(None),
        Some(v) => v.as_u64().map(|n| Some(index(n))).ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number"))),
    }
}
/// [`index_opt`] for a number that older versions recorded without checking it: in a saved step, any value
/// that is not a whole number of 0 or more reads as left out.
pub(crate) fn recorded_index(p: &Value, key: &str, cmd: &str) -> Result<Option<usize>> {
    if is_reading_saved_step() { Ok(p.get(key).and_then(Value::as_u64).map(index)) } else { index_opt(p, key, cmd) }
}
/// Validate all explicit targets before a command changes the document or selection.
pub(crate) fn checked_ids_param(s: &Session, p: &Value, key: &str, command: &str) -> Result<Vec<NodeId>> {
    checked_nodes_param(s, p, key, command, false)
}
/// The `key` list as [`checked_ids_param`] checks it; ruler guide nodes are taken too when
/// `guides`, else refused.
pub(crate) fn checked_nodes_param(s: &Session, p: &Value, key: &str, command: &str, guides: bool) -> Result<Vec<NodeId>> {
    let values =
        p.get(key).and_then(Value::as_array).ok_or_else(|| bad(command, format!("{key} must be an array of non-negative integer object ids")))?;
    values
        .iter()
        .enumerate()
        .map(|(index, value)| id_entry(value, key, index, command).and_then(|_| checked_node(s, value, command, guides)))
        .collect()
}

/// The objects a command acts on: `ids` when given (every one checked, and those inside another
/// given one dropped), else (`ids` left out) the selected objects. A null `ids` is an error.
pub(crate) fn checked_ids_or_selection(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    if given(p, "ids").is_some() { Ok(edit::outermost(&s.doc()?.doc, checked_ids_param(s, p, "ids", command)?)) } else { edit::selected_roots(s) }
}

pub(crate) fn checked_id(s: &Session, value: &Value, command: &str) -> Result<NodeId> {
    checked_node(s, value, command, false)
}
/// `value` as the id of a node of the active document; a ruler guide's is taken only when
/// `guides`.
pub(crate) fn checked_node(s: &Session, value: &Value, command: &str, guides: bool) -> Result<NodeId> {
    let id = value.as_u64().map(NodeId).ok_or_else(|| bad(command, format!("invalid object id {value}: expected a non-negative integer")))?;
    match s.doc()?.doc.node(id) {
        None => Err(bad(command, format!("no such object id {value}"))),
        // The guide commands take ruler guides by index.
        Some(n) if n.is_ruler_guide() && !guides => Err(bad(command, format!("id {value} is a ruler guide, not an object"))),
        Some(_) => Ok(id),
    }
}

/// `v` as a list of point indices: `None` unless it is an array of non-negative integers, so no
/// malformed index is dropped or wrapped round.
pub(crate) fn point_indices(v: &Value) -> Option<Vec<usize>> {
    v.as_array()?.iter().map(|i| usize::try_from(i.as_u64()?).ok()).collect()
}

/// The `[x, y]` that `p` gives for `key`: `None` when it is missing or not a list of exactly two
/// numbers. While a saved step plays, numbers after the first two are left out, as when the step was
/// recorded.
pub(crate) fn point_param(p: &Value, key: &str) -> Option<Point> {
    match p.get(key)?.as_array()?.as_slice() {
        [x, y] => Some(Point::new(x.as_f64()?, y.as_f64()?)),
        [x, y, ..] if is_reading_saved_step() => Some(Point::new(x.as_f64()?, y.as_f64()?)),
        _ => None,
    }
}

/// The `[x, y]` that `p` gives for `key`, or `None` when `p` leaves it out. Any other value, null
/// included, is an error: "`{key}` must be [x, y]". While a saved step plays, such a value reads as
/// an omitted one, as when the step was recorded.
pub(crate) fn optional_point(p: &Value, key: &str, cmd: &str) -> Result<Option<Point>> {
    match point_param(p, key) {
        None if given(p, key).is_some() && !is_reading_saved_step() => Err(bad(cmd, format!("`{key}` must be [x, y]"))),
        point => Ok(point),
    }
}

/// `[a, b, c, d, e, f]` affine coefficients.
pub fn matrix_param(p: &Value, key: &str) -> Option<Affine> {
    let a = p.get(key)?.as_array()?;
    if a.len() != 6 {
        return None;
    }
    let mut c = [0.0; 6];
    for (i, v) in a.iter().enumerate() {
        c[i] = v.as_f64()?;
    }
    Some(Affine::new(c))
}

/// The color `p` gives for `key`, read by [`color_value`]: `None` when `p` leaves it out. Any other
/// value that is not a color, null included, is an error: "bad color {v}".
pub(crate) fn color_param(p: &Value, key: &str, cmd: &str) -> Result<Option<Color>> {
    match given(p, key) {
        None => Ok(None),
        Some(v) => color_value(v).map(Some).ok_or_else(|| bad(cmd, format!("bad color {v}"))),
    }
}

/// `v` as an object id: an error unless it is a non-negative integer.
fn object_id(v: &Value) -> Result<NodeId> {
    v.as_u64().map(NodeId).ok_or_else(|| EngineError::Other(format!("object ids are non-negative integers, not {v}")))
}

/// The error for `id` given as step reference `r`, which only a batch resolves.
fn unresolved_reference(r: &str) -> EngineError {
    EngineError::Other(format!("`id` is the step reference {r:?}, which only `run` and `command_batch` resolve"))
}

/// The objects `p` names for a command whose `id` can only be an object id: its `ids`, else its
/// `id` as `ids` of one. A value that isn't an object id is an error, never the selection (#785).
/// `None` when `p` gives neither; a null `ids` or `id` is an error. The ids are not looked up in
/// the document.
pub(crate) fn named_ids(p: &Value) -> Result<Option<Vec<NodeId>>> {
    match given(p, "ids") {
        Some(Value::Array(a)) => return a.iter().map(object_id).collect::<Result<Vec<_>>>().map(Some),
        Some(v) => return Err(EngineError::Other(format!("`ids` must be an array of object ids, not {v}"))),
        None => {}
    }
    Ok(named_id(p)?.map(|id| vec![id]))
}

/// The object `p`'s `id` names, for a command whose `id` can only be an object id: a value that
/// isn't an object id, null included, is an error, never the selection (#785). `None` when `p`
/// leaves `id` out. The id is not looked up in the document.
pub(crate) fn named_id(p: &Value) -> Result<Option<NodeId>> {
    match given(p, "id") {
        None => Ok(None),
        Some(Value::String(r)) if r.starts_with('$') => Err(unresolved_reference(r)),
        Some(v) => object_id(v).map(Some),
    }
}

/// The object `p` gives as `key`, for a command that acts on the selection (or makes something new)
/// without it: `None` when `p` leaves it out. Any other value that isn't an object id (null,
/// `"abc"`, `"5"`, `true`, `{}`, `-1`, `2.5`) is an error under `cmd` that names `key`, never the
/// selection. The id is not looked up in the document.
pub(crate) fn object_param(p: &Value, key: &str, cmd: &str) -> Result<Option<NodeId>> {
    match given(p, key) {
        None => Ok(None),
        Some(Value::String(r)) if key == "id" && r.starts_with('$') => {
            Err(bad(cmd, format!("`id` is the step reference {r:?}, which only `run` and `command_batch` resolve")))
        }
        Some(v) => v.as_u64().map(|id| Some(NodeId(id))).ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number"))),
    }
}

/// Objects a command targets: its `ids`, else its `id` as `ids` of one ([`named_ids`]), else the
/// selection. An `ids` or `id` that isn't an object id is an error, never the selection. The
/// selection is refused while an object of a dynamic symbol instance's art is selected, as by
/// [`edit::selected_roots`].
pub(crate) fn targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    match named_ids(p)? {
        Some(ids) => Ok(ids),
        None => {
            edit::refuse_symbol_part(s)?;
            Ok(s.doc()?.selection.objects.clone())
        }
    }
}

pub(crate) fn ok() -> Result<Value> {
    Ok(Value::Null)
}

/// Does a paint command given `n` change its contents: a group or layer but a compound shape, or a
/// blend, whose steps follow its key objects (#12843)?
pub(crate) fn stands_for_contents(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. }) && !n.is_compound_shape()
}

/// Returns the object whose appearance draws selected or given object `n`: the outermost compound
/// path (#3692) or compound shape `n` is in, at any depth, else `n` itself, for every kind of object.
/// The compound draws everything in it, including a Live Paint group, which draws nothing of its own
/// there. [`leaf_targets`] changes this object's paint, and the proxies and the Stroke panel show it.
pub(crate) fn appearance_owner<'a>(d: &'a Document, n: &'a Node) -> &'a Node {
    d.appearance_owner(n)
}

/// Leaves whose appearance a paint command changes: groups, layers and blends expand to their
/// contents ([`stands_for_contents`]), and compound paths and compound shapes own their members'
/// appearance, so a member stands for its compound path or compound shape ([`appearance_owner`]),
/// which is listed once.
pub(crate) fn leaf_targets(s: &Session, ids: &[NodeId]) -> Result<Vec<NodeId>> {
    leaf_targets_with_contents(s, ids, false)
}

/// [`leaf_targets`] of an edit of the contents of `ids` themselves (`target: "contents"`): groups,
/// layers and blends in a compound expand to their contents too, and any other selected member of a
/// compound is edited on its own stack.
pub(crate) fn contents_targets(s: &Session, ids: &[NodeId]) -> Result<Vec<NodeId>> {
    leaf_targets_with_contents(s, ids, true)
}

fn leaf_targets_with_contents(s: &Session, ids: &[NodeId], contents: bool) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    let mut out = vec![];
    for id in ids {
        // A ruler guide has no appearance to paint, given or in a layer.
        let Some(n) = d.node(*id).filter(|n| !n.is_ruler_guide()) else { continue };
        let n = if contents { n } else { appearance_owner(d, n) };
        if stands_for_contents(n) {
            n.walk(&mut |c| {
                if (!c.is_container() && !c.is_ruler_guide()) || owns_members_appearance(c) {
                    out.push(c.id)
                }
            });
        } else {
            out.push(n.id);
        }
    }
    let comp: std::collections::HashSet<NodeId> = out.iter().filter(|id| d.node(**id).is_some_and(owns_members_appearance)).copied().collect();
    if !comp.is_empty() {
        // A compound shape's members lie at any depth in it.
        out.retain(|id| !d.ancestry(*id).is_some_and(|up| up.iter().rev().skip(1).any(|a| comp.contains(a))));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|id| seen.insert(*id));
    Ok(out)
}

/// [`leaf_targets`] of a command's [`targets`] (`ids`, `id` or the selection).
pub(crate) fn paint_targets(s: &Session, p: &Value) -> Result<Vec<NodeId>> {
    leaf_targets(s, &targets(s, p)?)
}

/// [`unique_name`] for names given one after another (an import): `next` keeps, per base, the number
/// after the last one tried, so a run of one name doesn't count up from 2 again for each copy. `fold`
/// gives the same text for names that `taken` doesn't tell apart: those are counted together. Names
/// only become taken meanwhile, so the result is the same.
pub(crate) fn unique_name_from(
    base: &str,
    next: &mut std::collections::HashMap<String, usize>,
    fold: impl Fn(&str) -> String,
    taken: impl Fn(&str) -> bool,
) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let i = next.entry(fold(base)).or_insert(2);
    loop {
        let n = format!("{base} {i}");
        *i += 1;
        if !taken(&n) {
            return n;
        }
    }
}

/// The most presets one presets file imports: each is looked up among the saved ones.
pub(crate) const MAX_IMPORTED_PRESETS: usize = 1000;

#[cfg(test)]
pub(crate) use effectcmd::effect_lists_matched;

/// A centerline traced off the UI thread for the dialog's preview, and what it traced.
pub use addons::{CenterlineFound, CenterlineRun};
pub(crate) use addons::{
    DecodedImages, MaskPixels, hides_its_colors, mask_colors_in_numbers_of, recolored_color_mask, refresh_color_masks, set_hidden_colors,
};
/// Packaging Tools' blanks and the objects their print leaves out, for the Fold Preview window.
pub use addons::{FoldAngles, fold_source, print_hidden, selection_fold_angles, selection_fold_lines};
pub use addons::{selection_has_corner_target, selection_has_edit_points_target, selection_has_releasable_container};
pub use appearance::CHARACTER_BLEND_WARNING;
pub use colorcmds::{Backdrop, contrast_measure, contrast_pick_backdrop, contrast_shown};
#[cfg(test)]
pub(crate) use docinfo::path_metrics_measured;
/// Document Info's category titles, the Objects category's count labels, and how its image rows
/// write a resolution and a number of bytes. [`PathMetrics`] is what [`Session::selection_path_metrics`] gives.
pub use docinfo::{CATEGORIES, OBJECT_LABELS, PathMetrics, byte_size, ppi_number};
pub use docmenu::guide_indexes;
pub use edit::{PASTE_NOT_CENTERED, check_paste};
pub(crate) use edit::{Unrecorded, artboard_tool_picks, has_remaining_clip_art, outermost, put_unrecorded, settle_interaction, typing_in_progress};
/// The Layers panel refuses the drops `layer.move` refuses, into a locked layer or group, and turns
/// its menus' entries off where the command would refuse.
pub use layer::{can_collect_in_new, can_collect_selection, can_toggle_layer_clip, locked_within};
pub use layerpanel::{RowsTaken, can_build_layers, can_release_to_layers, rows_taken};
pub use maskedit::STOP_EDITING_OPACITY_MASK;
/// How far `object.nudge` moves with its params.
pub use object::nudge_distance;
pub(crate) use object::{
    KEY_OBJECT_EACH, add_flat_warning, bounds_rewrite, can_resize_repeater_extent, repeater_extent_option, transform_with_snap_warning,
};
pub(crate) use object::{
    aligned_symbols, fit_released_clips, keep_aligned_in, refresh_clips, refresh_pixel_aligned, released_clips, snaps_after_edit,
};
#[cfg(test)]
pub(crate) use object::{lengths_measured, transform_character_tiles};
/// The rules `object.scale`, `object.reflect` and `object.shear` check their params with.
pub use object::{reflect_axis, scale_factors, shear_matrix, shear_tangent};
pub use object::{selection_has_clipping_release_target, selection_has_ungroup_target};
pub(crate) use paint::{colorized_images, paint_from, painting_tool_of};
pub use plugin_call::{Location, ParamsPlace, key_location, location_in, location_keys};
pub use select::SIMILAR;
pub(crate) use vectorcraft_doc::range::parse_range;

/// Whether the command explicitly requests the default-paint route, before it runs.
pub(crate) fn asks_defaults_only(id: &str, p: &Value) -> bool {
    paint::asks_defaults_only(p) || (id == "paint.sampleColor" && xform::sample_has_empty_ids(p))
}

/// What the fill and stroke proxies read from the selected objects, kept with the selection
/// ([`crate::doc_state::SelectionRecord`]).
pub(crate) use paint::SelectionPaints;
/// The faces and edges of Live Paint groups among objects that count with their group
/// ([`crate::DocState::live_paint_covered_kept`] keeps an empty answer).
pub(crate) use paint::live_paint_covered;
pub(crate) use paint::picked_mesh_points_of;
#[cfg(test)]
pub(crate) use paint::{PAINTS_READ, WEIGHTS_READ};
#[cfg(test)]
pub(crate) use stroke::ENCLOSURE_NODES_READ;

/// A date param in Unix seconds that defaults to the clock: `None` when absent (now, see
/// [`clock_date`]), `Some(None)` for null (no date), else `Some(Some(seconds))`.
pub(crate) fn date_param(p: &Value, key: &str, cmd: &str) -> Result<Option<Option<i64>>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v.as_i64().map(|t| Some(Some(t))).ok_or_else(|| bad(cmd, format!("{key} must be Unix seconds (an integer) or null"))),
    }
}

/// The date a command stamps: `given` (see [`date_param`]), else now (none on the web, which has
/// no clock). It joins the running command's journal entry as `key`, so a replay of the journal
/// gives the same date whenever it runs (an action leaves it out: [`crate::Session::journal_for_action`]).
pub(crate) fn clock_date(s: &mut Session, key: &str, given: Option<Option<i64>>) -> Option<i64> {
    let t = given.unwrap_or_else(vectorcraft_doc::metadata::output_time);
    s.note_journal(key, serde_json::json!(t));
    t
}

/// The Transparency panel's state ([`Session::transparency_info`]).
pub use opacitymask::TransparencyInfo;

pub(crate) use xform::repeats_artboards;
/// Eyedropper Options (`Prefs::eyedropper`).
pub use xform::{AppearanceAttrs, EyedropperAttrs, EyedropperOptions, FillAttrs, StrokeAttrs};

/// The shape modes of the selected compound-shape members (the Pathfinder panel lights theirs).
pub use compoundshape::selected_member_modes;

/// Make Compound Shape's warning when a member is an open path that encloses no area.
pub use compoundshape::OPEN_PATHS_ADD_NO_AREA;

/// The repeats the selection names: each selected node's nearest repeat, itself included.
pub use patterncmds::selected_repeats;

/// Whether Make Repeater can make a Repeater from the selection when the call gives no options, else the reason it
/// refuses. Only the command itself checks that the result stays within the canvas range.
pub use repeater::can_make_repeater;

/// The reason Make Repeater gives when no object can be the boundary, and the Create Mode it takes from the
/// preferences.
pub use repeater::{REPEATER_BOUNDARY_KINDS, repeater_create_mode};

/// Which settings the next Make Repeater starts from, for a frontend that keeps [`can_make_repeater`]'s result.
pub use repeater::last::{RepeaterStartKey, repeater_start_key};

/// Pathfinder Options (`Prefs::pathfinder`).
pub use pathops::{PATHFINDER_PRECISION_RANGE, PathfinderOptions};

/// The Pathfinder Options a new Pathfinder effect takes (`effect.apply`).
pub use effectcmd::pathfinder_effect_options;

/// The offsets of a preview of the Offset Path effect, made off the UI thread.
pub use effectcmd::OffsetRun;

/// What the steps of an action editor need for an effect: the defaults of a new step, and the check of
/// an effect's `params`.
pub use effectcmd::{set_new_effect_step_defaults, validate_effect_params};

/// The Attributes panel's state ([`Session::attributes_info`]) and how many recent URLs it keeps.
pub use attributes::RECENT_URLS;
pub use overprint::AttributesInfo;

/// Object → Flatten Transparency settings (`object.flattenTransparency`).
pub use flatten::FlattenOptions;

/// A built-in or saved flattener preset ([`crate::Prefs::flattener_presets`]).
pub use flatten::FlattenerPreset;

/// A saved Gradient panel preset ([`crate::Prefs::gradient_presets`]) and a row of the Presets list.
pub use gradpresets::{GradientPreset, GradientPresetEntry};

/// A saved Image Trace preset ([`crate::Prefs::trace_presets`]), and a change to the saved presets.
pub use buildcmds::{TracePreset, TracePresetChange};

/// The `format`, extensions and largest size of the tracing presets files
/// `imageTrace.presets.export` writes and `imageTrace.presets.import` reads.
pub use buildcmds::{TRACE_PRESET_EXTS, TRACE_PRESET_FORMAT, TRACE_PRESET_MAX_BYTES};

/// An Image Trace made off the UI thread, and what it traced (#3098).
pub use buildcmds::{TraceRun, Traced, image_trace_target};

/// The Image Trace setting that saved settings can hold and that has no effect.
pub use buildcmds::REMOVED_TRACE_SETTING;

/// Retype's search of the installed fonts, made off the UI thread.
pub use retype::{RetypeFound, RetypeRun, RetypeSearch};

/// Retype's search for similar fonts to download, made off the UI thread.
pub use retype::{SimilarFont, SimilarResult, SimilarSearch};

/// The saved Image Trace presets' revision and latest changes ([`crate::Session`] keeps them).
pub(crate) use buildcmds::TracePresetChanges;

/// Whether an object is an Image Trace object, the source image of one, or the seam fills group in
/// one.
pub(crate) use buildcmds::{TRACE_NAME, is_seam_fills, is_trace_group, is_trace_source};

/// How many shapes the selected objects give the Pathfinder panel.
pub use pathops::{OperandTaker, operand_count};

/// The tile counts Create Object Mosaic would use (the dialog's Use Ratio button sets them).
pub use menucmds::mosaic_counts;
pub use menucmds::transform_each_move_limit;
/// The Pathfinder and Expand Compound Shape warning for an incomplete geometry effect, for integration tests.
#[doc(hidden)]
pub use pathops::INCOMPLETE_EFFECT_WARNING;
/// The Shape Mode commands' warning when a selected open path encloses no area.
pub use pathops::SHAPE_MODE_OPEN_PATH_NO_AREA;

/// The gaps View › Show Live Paint Gaps shows on a Live Paint group.
pub use buildcmds::live_paint_gaps;

/// Whether Reset Transformation changes a symbol instance (the Symbols panel menu and the
/// Control bar enable it when it changes one).
pub use brushsym::reset_transformation_changes;

/// Whether an object is a symbol set (the Symbolism Tools Options' Symbol Set Density applies to
/// the selected ones).
pub use brushsym::is_symbol_set;

/// The objects the brush commands change, and the brush an object's top stroke draws with (the Brushes
/// panel and Brush Options read them).
pub use brushsym::{brush_targets, drawn_brush};

/// The Symbols panel's current symbol, as `symbol.list` answers it (the panel reads it on every
/// frame without running the command).
pub use brushsym::current_symbol;
/// Whether anything Delete Symbol would change places a symbol, for the question it asks.
pub use brushsym::symbol_in_use;

/// Whether a symbol instance has changes of its own (Reset Symbol Instance undoes them), and the
/// symbol that the nested symbol instance selected with Direct Selection shows (the Symbols panel
/// and the Control bar read them).
pub use brushsym::{instance_changed, picked_nested_symbol};

/// The variants of dynamic symbols worked out again after an edit, those nothing draws deleted, and whether
/// two documents have the same symbols.
pub(crate) use brushsym::{drop_unused_variants, refresh_symbol_variants, same_symbols};

/// The byte order of UTF-16 text without a byte-order mark, by Import Data Sets' rule (the Graph
/// Data window reads files by it too).
pub use variablecmds::utf16_order_without_mark;

/// How the Graph Data window's Import Data and Import Data Sets' `%` columns read a graph data
/// file: its size limit, its text, its cells (those of a pasted block too) and the data
/// `graph.setData` takes from them.
pub use graph::{MAX_GRAPH_DATA_FILE, graph_block_from_text, graph_cell_text, graph_data_from_grid, graph_data_text, graph_grid_from_text};

/// The kind of variable that drives an object's content (`variable.setBinding`).
pub(crate) use variablecmds::content_kind;
/// The Variables panel's sort (`variable.sort`) and its rows in that order.
pub use variablecmds::{VariableSort, VariableSortKey, variable_order};

/// Command ids kept only so older scripts keep working: `(alias, the command it duplicates)`.
/// They run as before but the command palette leaves them out (it lists the command once).
pub const ALIASES: &[(&str, &str)] =
    &[("object.convertDocumentColorMode", "file.documentColorMode"), ("addon.pathtools.bridge", "addon.pathtools.commonTangents")];

/// Is `id` an [`ALIASES`] entry?
pub fn is_alias(id: &str) -> bool {
    ALIASES.iter().any(|(a, _)| *a == id)
}
