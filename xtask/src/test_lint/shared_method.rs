//! The `shared-method` rule: code that does by itself what a shared method does.
//!
//! [`ROWS`] lists the shared methods. A row names the calls that go around one, where the row applies, the
//! method to use, the reason, and the functions that keep the direct call. A new shared method needs a row
//! and no code.
//!
//! Unlike the other rules, this one reads every file at every run and fails on every hit, also in lines
//! that a change leaves alone, and an `allow` comment does not exempt one. A function that has to keep the
//! direct call goes into [`Row::keeps`]. An entry whose function no longer has the call fails the check too,
//! so the list only gets shorter. Places that are older than their row and still have to move go into
//! [`Row::older`], with their number in each function: one more fails the check, and one less does too until
//! the number is lowered.
//!
//! The rule reads code: a name in a comment or a string is no hit. It follows the imports of the file
//! (`use craft_doc::pcraft_layer_rgba as layer;`), `crate::`, `self::` and `super::`. It does not follow a
//! name that another file exports again, so a row lists each path that a function has. It does not follow a
//! `type` that renames another one either. A `*` import of a module that has the shared method hides an import
//! of the same name around its block.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::counted_rows::impl_head;
use super::double_borrow::has_left;
use super::flow::{Callable, KEYWORDS, arguments, callables, receiver, type_path};
use super::hand_caption::captions;
use super::loops::shipped;
use super::name_scopes::binders;
use super::reach::param_spans;
use super::thread_spawn::{Import, builds, ends_with_word, imports, parameter_list};
use super::{
    CfgSpan, File, angle_end, associated_generics, associated_item_header, cached_read, cfg_spans_of, contains, crate_of, discover_path_overrides,
    enclosing_block, enclosing_open, generic_place, generic_span, inline_module_name, inline_modules, is_assignment, is_ident, matching, module_cfgs,
    norm, opens_angle, parallel, pattern_binds, read_small, shadow_binding, skip_turbofish, skip_ws, statement_start, with_root_routes, words,
};

/// Where the rows are, for the messages.
const TABLE: &str = "xtask/src/test_lint/shared_method.rs";

/// How many imports a path is followed through.
const STEPS: usize = 8;

/// A shared method and the calls that go around it.
struct Row {
    /// What goes around the method:
    /// - `a::b::name`: a function or a constant, called or passed on as a value;
    /// - `a::b::Type { ..Default::default() }`: a literal of that type that takes the fields it does not name from
    ///   `Default::default()`;
    /// - `.name()`: a call of a method of that name, whatever its type is;
    /// - `.name(_, _)`: such a call with as many arguments as there are `_`;
    /// - `a.b`: any use of that field, and not a call of a method of that name;
    /// - `.b`: a use of that field of any value, and not an assignment to it;
    /// - `a.b =`: an assignment to that field, also one such as `+=`. `.b =` is an assignment to that field of
    ///   any value;
    /// - `Type::new(caption) before its control`: a caption that a widget of that name draws right before the
    ///   control with the same caption ([`captions`]);
    /// - `a.strip_prefix(_).parse()`: a part of the text `a` that is parsed after its start was cut off, also as
    ///   `a[n..]`, and also when a `let` or the parameter of a closure holds the part ([`parses_end`]).
    ///
    /// With a dot at the start, `.a.b` or `.a.b =`, the `a` is a field too, and no local of that name. With
    /// `a()` in place of the `a`, as in `.a().b`, the `b` is a field of what a call of `a` gives. The rule
    /// does not follow a local that holds it.
    calls: &'static [&'static str],
    /// The start of the paths of the files that the row applies to.
    within: &'static [&'static str],
    /// Include test code and look up names with the imports of all builds together.
    tests: bool,
    /// The shared method. A path between backticks is a name that the rule knows in a `*` import.
    instead: &'static str,
    /// What goes wrong without it.
    reason: &'static str,
    /// The functions that keep the direct call. The shared method itself is one of them.
    keeps: &'static [Keep],
    /// The direct calls that are older than the row and still have to move to the shared method.
    older: &'static [Older],
}

/// A function that keeps a direct call.
struct Keep {
    file: &'static str,
    /// Its name with any inline modules in the file and the type of its `impl`, such as `cpu::App::status`. The
    /// type is written as in the `impl`, so a function of `impl a::App` is `a::App::status`.
    function: &'static str,
    /// Why it does, or the item that moves it.
    why: &'static str,
}

/// A function with direct calls that are older than their row.
struct Older {
    file: &'static str,
    /// Its name as in [`Keep::function`].
    function: &'static str,
    /// How many of the row's calls it has.
    places: usize,
}

const ROWS: &[Row] = &[
    Row {
        calls: &[".ui.status ="],
        within: &["crates/ui-egui/src/", "apps/"],
        tests: false,
        instead: "`VectorcraftApp::status(text)`",
        reason: "it counts the message so a job that ends later does not replace it, and clears the previous message's command warnings, print details, and reveal error",
        keeps: &[
            Keep { file: "crates/ui-egui/src/app/commands.rs", function: "VectorcraftApp::status", why: "it is the shared method" },
            Keep {
                file: "crates/ui-egui/src/app/commands.rs",
                function: "VectorcraftApp::set_command_error",
                why: "a job whose callback runs the command puts its own label before the error while no message is counted",
            },
            Keep {
                file: "crates/ui-egui/src/app/commands.rs",
                function: "VectorcraftApp::refresh_replace_font_warning",
                why: "it shortens the warning that is shown, which is no new message",
            },
            Keep {
                file: "crates/ui-egui/src/dialogs/package.rs",
                function: "packaged",
                why: "the job that calls it puts its own label before the error while no message is counted",
            },
            Keep {
                file: "crates/ui-egui/src/panels/three_d.rs",
                function: "show_rendered_warning_of",
                why: "it can repeat the warning of a live edit, which the next edit clears while no other message is counted",
            },
            Keep {
                file: "crates/ui-egui/src/panels/three_d/raster.rs",
                function: "ok",
                why: "it can repeat the warning of a live edit, which the next edit clears while no other message is counted",
            },
        ],
        older: &[],
    },
    Row {
        calls: &[".layers ="],
        within: &["crates/engine/src/cmd/clipboard", "crates/engine/src/cmd/fileio"],
        tests: false,
        instead: "`cut_to_layers(doc, layers)` of crates/engine/src/cmd/clipboard/resources/cut_out.rs",
        reason: "a copy of a document with other layers still has the symbols, swatches, styles and records that only the objects left out use, and a file or the clipboard gets them",
        keeps: &[
            Keep { file: "crates/engine/src/cmd/clipboard/resources/cut_out.rs", function: "cut_to_layers", why: "it is the shared method" },
            Keep {
                file: "crates/engine/src/cmd/clipboard.rs",
                function: "Clipboard::linked_document",
                why: "it fills a new document with what the clipboard holds",
            },
            Keep {
                file: "crates/engine/src/cmd/clipboard/objects/read.rs",
                function: "read",
                why: "it fills a new document with the objects it reads",
            },
            Keep {
                file: "crates/engine/src/cmd/clipboard/objects/write.rs",
                function: "Writer::expanded",
                why: "Object > Expand runs in the copy, and the clipboard gets the objects with the resources they use",
            },
            Keep { file: "crates/engine/src/cmd/fileio/encode.rs", function: "bounds_without", why: "the copy is measured and not written" },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "without_unused_resources",
                why: "the copy is searched for the names of symbols and patterns",
            },
            Keep { file: "crates/engine/src/cmd/fileio/export.rs", function: "writes_band_fallback", why: "the copy is searched for images" },
            Keep { file: "crates/engine/src/cmd/fileio/export.rs", function: "writes_blend_loss", why: "the copy is searched for images" },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "shows_incomplete_effect",
                why: "the copy is baked to look for effects left incomplete and not written",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "art_over_regions",
                why: "the SVG writer writes only the resources that the art of the copy uses, and the editing copy in the file is of the document",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "selection_doc",
                why: "the document is cut out already, and a text file has its objects on one layer",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "alone",
                why: "the copy is measured and not written, which the next row checks",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "all_crops",
                why: "the copy is searched for placed files and not written, which the next row checks",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "shown_art",
                why: "the copy is searched for the objects and definitions that the pages draw",
            },
            Keep { file: "crates/engine/src/cmd/fileio/importer.rs", function: "build", why: "it fills a new document with the objects it reads" },
            Keep { file: "crates/engine/src/cmd/fileio/legacy_ai.rs", function: "flattened", why: "the copy is drawn into an image" },
            Keep {
                file: "crates/engine/src/cmd/fileio/legacy_ai/symbols.rs",
                function: "place",
                why: "it changes the objects on the layers and puts the layers back",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/load.rs",
                function: "reflow_edited_threads",
                why: "the layers hold the same objects with their type set again",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/outlines.rs",
                function: "TypeOutliner::document",
                why: "it changes the objects on the layers and puts the layers back",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/outlines.rs",
                function: "TypeOutliner::layers",
                why: "it puts back the layers from before an outline",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/pdf.rs",
                function: "pdf_art",
                why: "the copy is drawn and searched for warnings, and is not written",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/save.rs",
                function: "keep_art_on",
                why: "the file of one artboard of a document keeps the resources of the document",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/svg.rs",
                function: "art_written_as",
                why: "the copy gets the resources that the written art uses, to look for warnings",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/svg.rs",
                function: "padding_sources_report_warning",
                why: "the copy is searched for warnings",
            },
        ],
        older: &[],
    },
    Row {
        calls: &["vectorcraft_engine::cmd::fileio::export::alone", "vectorcraft_engine::cmd::fileio::export::all_crops"],
        within: &["crates/engine/src/"],
        tests: false,
        instead: "`cut_out(doc, ids, bounds, name)` of the same file",
        reason: "the copy is for measuring and has every resource of the document, which a file of some objects must not have",
        keeps: &[
            Keep { file: "crates/engine/src/cmd/fileio/export.rs", function: "crop_by", why: "it measures the copy" },
            Keep { file: "crates/engine/src/cmd/fileio/export.rs", function: "OutputCrops::crop_as", why: "it measures the copy" },
            Keep { file: "crates/engine/src/cmd/fileio/export.rs", function: "OutputCrops::with_boxes", why: "it measures the copy" },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "OutputCrops::of",
                why: "it finds the placed files that the copy shows",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "OutputCrops::own",
                why: "it finds the placed files that the copy shows",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/export.rs",
                function: "OutputCrops::measure",
                why: "it reads the placed files that the copy shows",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/screens.rs",
                function: "empty_rows",
                why: "it checks whether a format draws anything of the copy, which is not written",
            },
        ],
        older: &[],
    },
    Row {
        calls: &["craft_doc::pcraft_layer_rgba", "craft_doc::pcraft_layer_rgba_with_cancel"],
        within: &["crates/", "apps/"],
        tests: false,
        instead: "`craft_doc::PcraftLayers`",
        reason: "the function opens the file and reads its list of layers again for each layer",
        keeps: &[],
        older: &[],
    },
    Row {
        calls: &["Text::new(caption) before its control"],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`Field::new(caption)` around the control (`FieldLayout::Above` places the caption over it), in a `FieldGroup` with the fields beside it, or in a `Grid` for fields side by side",
        reason: "a caption that is placed by hand does not line up with the captions and controls of the other fields",
        keeps: &[
            Keep {
                file: "crates/ui-egui/src/panels/doc_info.rs",
                function: "row",
                why: "it is the shared row for a value to read, which stands at the end of the row or wraps under its label",
            },
            Keep {
                file: "crates/ui-egui/src/dialogs/graph_data.rs",
                function: "column_width",
                why: "the caption and its field move to the next line together and stay side by side in a narrow window, where a `Field` cuts the caption",
            },
        ],
        older: OLDER_CAPTIONS,
    },
    Row {
        calls: &["egui::Grid::new", ".columns(_, _)", ".columns_const()", "egui::Ui::columns", "egui::Ui::columns_const"],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`craft::ui::layout_components::Grid`",
        reason: "it puts its cells one under another where they do not fit beside each other",
        keeps: &[],
        older: &[],
    },
    Row {
        calls: &[
            "services.reveal",
            "services.open_file",
            "services.open_file_url",
            "services.open_in_photocraft",
            "services.open_in_application",
            "craft::platform::open::reveal",
            "craft::platform::open::open_file",
            "craft::platform::open::open_with",
            "craft::platform::open::open_external",
            "craft::platform::open::open_url_with",
            "std::process::Command::new",
        ],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`io::reveal_path`, `io::open_in_app` or `io::open_original`",
        reason: "they refuse a control request, whose folders do not limit what another app does",
        keeps: &[
            Keep {
                file: "crates/ui-egui/src/app/links.rs",
                function: "VectorcraftApp::open_pending_url",
                why: "it opens the URL given to `open_url`, whose callers with a file are checked by the row of `io::file_url`",
            },
            Keep {
                file: "crates/ui-egui/src/io/export.rs",
                function: "can_reveal",
                why: "it asks whether there is a file manager and opens nothing",
            },
            Keep {
                file: "crates/ui-egui/src/io/export.rs",
                function: "show_in_file_manager",
                why: "`reveal_path` calls it after the check, and an export that a person asked for calls it when it ends",
            },
            Keep {
                file: "crates/ui-egui/src/io/export.rs",
                function: "open_in_app_for_person",
                why: "`open_in_app` calls it after the check, and a PDF save that a person asked for calls it when it ends",
            },
            Keep { file: "crates/ui-egui/src/io/export.rs", function: "open_original", why: "it is a shared method" },
            Keep { file: "crates/ui-egui/src/original_editor.rs", function: "launch", why: "`open_original` calls it after the check" },
            Keep {
                file: "crates/ui-egui/src/prefs_dialog/model.rs",
                function: "shown_here",
                why: "it asks whether an app can be chosen for Edit Original and opens nothing",
            },
        ],
        older: &[],
    },
    Row {
        calls: &[
            "vectorcraft_ui_egui::io::file_url",
            "vectorcraft_ui_egui::io::export::file_url",
            "vectorcraft_ui_dialogs::io::file_url",
            "vectorcraft_ui_dialogs::io::export::file_url",
        ],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`io::save::view_written(app, reply)` in `ui-egui`, which a dialog's reply goes to",
        reason: "it opens the written file only for a person, and once the file is there",
        keeps: &[
            Keep {
                file: "crates/ui-egui/src/io/save.rs",
                function: "open_written_pdf",
                why: "`view_written` and `view_file` call it only for a person, once the file is written",
            },
            Keep {
                file: "crates/ui-egui/src/dialogs/save_for_web.rs",
                function: "browser_preview",
                why: "it refuses automation before it writes the page",
            },
            Keep {
                file: "crates/ui-egui/src/dialogs/svg_options.rs",
                function: "browser_preview",
                why: "it refuses automation before it writes the file",
            },
            Keep {
                file: "crates/ui-dialogs/src/javascript_files.rs",
                function: "body",
                why: "it fills the linked script's URL field from the picked path",
            },
        ],
        older: &[],
    },
    Row {
        calls: &["vectorcraft_ui_dialogs::panels::color_key", "vectorcraft_ui_egui::panels::color_key", "vectorcraft_render::color_settings_key"],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`panels::picture_key()`, or `panels::picture_key_of(cms)` for a picture in the colors of its own document. Add `panels::definitions(doc)` where the art can draw symbols, patterns, brushes or images by name, and `panels::node_version(node)` for the object",
        reason: "art can hold plug-in effects and pure CMYK black, so a picture kept under the color settings alone stays as it is when a plug-in is installed or removed, or when the canvas shows that black in another way",
        keeps: COLOR_KEYS,
        older: &[],
    },
    Row {
        calls: &[
            "vectorcraft_render::RenderOptions::default",
            "vectorcraft_render::RenderOptions { ..Default::default() }",
            ".render_region()",
            ".render_region_words()",
            ".render_node()",
            ".render_node_words()",
            ".render_node_thumbnail()",
            ".render_node_thumbnail_words()",
            ".render_thumbnail()",
            ".render_thumbnail_words()",
        ],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`vectorcraft_render::RenderOptions::for_preview()` or `vectorcraft_render::RenderOptions::for_region_preview(white)`, with a method that takes options, such as `render_region_with`",
        reason: "the defaults show pure CMYK black in the color of its ink, also when the canvas shows it as RGB black",
        keeps: &[
            Keep {
                file: "crates/ui-dialogs/src/graphics.rs",
                function: "region_image_overprints",
                why: "it shows a printed sheet, which the setting for the screen does not change",
            },
            Keep { file: "crates/ui-egui/src/graphics.rs", function: "transparent_region", why: "it draws the marks of a printed sheet" },
            Keep {
                file: "crates/ui-egui/src/canvas/raster.rs",
                function: "trace_options",
                why: "`frame_options` sets the black of the canvas, and the other caller reads no colors",
            },
            Keep {
                file: "crates/ui-egui/src/panels/brushes.rs",
                function: "sample_definition",
                why: "the color that it reads goes into the document",
            },
        ],
        older: &[],
    },
    Row {
        calls: &[
            "std::hash::RandomState::new",
            "std::hash::RandomState::default",
            "std::collections::hash_map::RandomState::new",
            "std::collections::hash_map::RandomState::default",
        ],
        within: &["crates/", "apps/"],
        tests: false,
        instead: "`getrandom::fill` or `getrandom::u64`",
        reason: "each load of the web app gets the same keys, and no error tells that the system gave no random numbers",
        keeps: &[
            Keep {
                file: "crates/doc/src/id_index.rs",
                function: "multiplier",
                why: "it spreads the entries of hash maps in memory, and nothing outside this run reads it",
            },
            Keep {
                file: "crates/engine/src/cmd/pathops.rs",
                function: "aside_mark",
                why: "it names a mark that an operation takes off its art again, and the mark needs no secret",
            },
            Keep {
                file: "crates/eps/src/ai_editing/writer/copies.rs",
                function: "StandIns::default",
                why: "it marks names that a save shortens in memory, and a save without random numbers must not fail",
            },
            Keep {
                file: "crates/js/src/interp.rs",
                function: "random_seed_from",
                why: "`Math.random` cannot fail, so it still gets a seed when the system has no random numbers",
            },
        ],
        older: &[],
    },
    Row {
        calls: &[".reid(_)"],
        within: &["crates/addons/src/", "crates/effects/src/", "crates/engine/src/cmd/", "crates/flatten/src/", "crates/graph/src/"],
        tests: false,
        instead: "`Document::reid_with_connectors` for one object, `Document::reid_connector_parts` for objects copied together or `Document::reid_drawn` for art that is drawn",
        reason: "it detaches the connectors in the copy from the objects copied with them",
        keeps: REID_KEEPS,
        older: &[],
    },
    Row {
        calls: &[
            "vectorcraft_engine::cmd::links::LinkBase::default",
            "vectorcraft_engine::cmd::fileio::encode",
            "vectorcraft_engine::cmd::fileio::encode::encode",
            "vectorcraft_engine::cmd::fileio::encode_all",
            "vectorcraft_engine::cmd::fileio::encode::encode_all",
            "vectorcraft_engine::cmd::fileio::encode_with_notes",
            "vectorcraft_engine::cmd::fileio::encode::encode_with_notes",
            "vectorcraft_engine::cmd::fileio::encode_with_warnings",
            "vectorcraft_engine::cmd::fileio::encode::encode_with_warnings",
            "vectorcraft_engine::cmd::fileio::pdf::encode",
        ],
        within: &["crates/engine/src/", "crates/ui-egui/src/", "crates/ui-dialogs/src/", "apps/"],
        tests: false,
        instead: "`LinkBase::of(st)`, or `LinkBase::file(path)` for a file that is not open, with an encoder that takes a base, such as `encode_all_with_base`",
        reason: "a linked file is then not looked for beside the document, and the output gets its preview",
        keeps: &[
            Keep { file: "crates/engine/src/cmd/fileio/encode.rs", function: "encode", why: "it is for a document with no file" },
            Keep { file: "crates/engine/src/cmd/fileio/encode.rs", function: "encode_all", why: "it is for a document with no file" },
            Keep { file: "crates/engine/src/cmd/fileio/encode.rs", function: "encode_with_notes", why: "it is for a document with no file" },
            Keep { file: "crates/engine/src/cmd/fileio/encode.rs", function: "encode_with_warnings", why: "it is for a document with no file" },
            Keep { file: "crates/engine/src/cmd/fileio/pdf.rs", function: "encode", why: "it is for a document with no file" },
            Keep {
                file: "crates/engine/src/cmd/fileio/hpgl.rs",
                function: "with_plotted",
                why: "its callers give the document its placed files back first, and it only measures the art",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/pdfimport.rs",
                function: "thumbnail",
                why: "the art of an imported file holds no link to a file beside it",
            },
            Keep {
                file: "crates/engine/src/cmd/links.rs",
                function: "files_linked",
                why: "it lists the files found from the document and those found without it",
            },
        ],
        older: &[],
    },
    Row {
        calls: &[".page_knockout"],
        within: &["crates/", "apps/"],
        tests: false,
        instead: "`Document::in_knockout_page(id)`",
        reason: "the art of an opacity mask or a pattern that is being edited is drawn apart from the page, so it is in no knockout page",
        keeps: &[
            Keep { file: "crates/doc/src/document_ext.rs", function: "Document::in_knockout_page", why: "it is the shared method" },
            Keep { file: "crates/doc/src/document_ext.rs", function: "Document::layers_in_knockout_page", why: "it is the shared method for layers" },
            Keep { file: "crates/doc/src/document.rs", function: "Document::same_outside_layers", why: "it compares the setting of two documents" },
            Keep {
                file: "crates/engine/src/cmd/effectcmd.rs",
                function: "expand_brushed_art",
                why: "it turns the setting off while the art of a mask takes the place of the layers, and puts it back",
            },
            Keep {
                file: "crates/engine/src/cmd/fileio/outlines.rs",
                function: "TypeOutliner::objects",
                why: "it turns the setting off while the art of a mask or a definition takes the place of the layers, and puts it back",
            },
            Keep {
                file: "crates/engine/src/cmd/fonts.rs",
                function: "Printed::for_layers",
                why: "the document of an output has no layer of an edited mask, and the writers draw that of an edited pattern in the page's group",
            },
            Keep { file: "crates/engine/src/cmd/library.rs", function: "document_notes", why: "it reads the setting of the page" },
            Keep { file: "crates/engine/src/cmd/opacitymask.rs", function: "flag", why: "it changes the setting of the page" },
            Keep { file: "crates/engine/src/cmd/opacitymask.rs", function: "toggle_page", why: "it changes the setting of the page" },
            Keep { file: "crates/engine/src/cmd/opacitymask.rs", function: "info", why: "it reports the setting of the page" },
            Keep {
                file: "crates/engine/src/cmd/rasterfx.rs",
                function: "rasterize_effect_image",
                why: "it turns the setting off while it draws a copy that is in no layer, and puts it back",
            },
            Keep {
                file: "crates/engine/src/cmd/rasterfx.rs",
                function: "render_with",
                why: "it turns the setting off while it draws an object that is in no layer, and puts it back",
            },
            Keep {
                file: "crates/engine/src/cmd/rasterfx.rs",
                function: "staged_document",
                why: "the document of an output has no layer of an edited mask, and the writers draw that of an edited pattern in the page's group",
            },
            Keep {
                file: "crates/engine/src/cmd/rasterfx.rs",
                function: "flatten",
                why: "the document of an output has no layer of an edited mask, and the writers draw that of an edited pattern in the page's group",
            },
            Keep {
                file: "crates/eps-read/src/import/native/symbols_left_out.rs",
                function: "Instances::of",
                why: "a document that is being read from such a file has no layer that is being edited",
            },
            Keep {
                file: "crates/flatten/src/apply.rs",
                function: "with_page_knockout",
                why: "it compares the setting with the one that the copy gets",
            },
            Keep {
                file: "crates/flatten/src/art.rs",
                function: "with_knockout_around",
                why: "it compares the setting with the one that the copy gets",
            },
            Keep {
                file: "crates/flatten/src/art.rs",
                function: "shared_knockout",
                why: "it gives the setting of the page where the objects share no layer or group that changes it",
            },
            Keep {
                file: "crates/flatten/src/art.rs",
                function: "knockout_changes",
                why: "it compares the setting with what the shared method says of the object",
            },
            Keep {
                file: "crates/flatten/src/place.rs",
                function: "Places::new",
                why: "it makes the frame of the page, and one beside it for the layers that the shared method leaves out",
            },
            Keep {
                file: "crates/pdf/src/export/entry.rs",
                function: "export_with_report_inner",
                why: "a page that is a knockout group has no PDF layers, whatever its objects are",
            },
            Keep {
                file: "crates/pdf/src/export/entry.rs",
                function: "writes_hidden_layers",
                why: "a page that is a knockout group has no PDF layers, whatever its objects are",
            },
            Keep {
                file: "crates/pdf/src/export/exporter.rs",
                function: "Exporter::new",
                why: "the exported document has no layer of an edited mask, and the page's group holds every layer of it",
            },
            Keep { file: "crates/pdf/src/export/writer.rs", function: "Writer::page", why: "it writes the group of the page" },
            Keep {
                file: "crates/render/src/changed.rs",
                function: "moved_rigidly",
                why: "it asks for the page, and gives up while a mask or a pattern is edited",
            },
            Keep {
                file: "crates/render/src/encode/psd.rs",
                function: "Parts::add_parts",
                why: "the exported document has no layer of an edited mask, and the parts are drawn as art of the page",
            },
            Keep {
                file: "crates/render/src/encode/psd.rs",
                function: "Parts::over",
                why: "the exported document has no layer of an edited mask, and the parts are drawn as art of the page",
            },
            Keep {
                file: "crates/render/src/renderer.rs",
                function: "Renderer::draw_page",
                why: "it draws the group of the page, without the layer that is being edited",
            },
            Keep {
                file: "crates/render/src/renderer/clipped_art.rs",
                function: "Renderer::clipped_isolated_art",
                why: "it draws nothing while a mask is edited, and is not called for the pattern that is being edited",
            },
            Keep {
                file: "crates/svg/src/export.rs",
                function: "write",
                why: "the exported document has no layer of an edited mask, and the page's group holds every layer of it",
            },
            Keep { file: "crates/ui-egui/src/panels/transparency.rs", function: "menu_states", why: "it shows the setting of the page" },
        ],
        older: &[],
    },
    Row {
        calls: &["vectorcraft_render::encode::held_placed_keys"],
        within: &["crates/engine/src/"],
        tests: false,
        instead: "`placed_links(part)` of crates/engine/src/cmd/place/document.rs",
        reason: "equal files placed from two folders have keys with and without a copy number, and links looked up by the exact key leave out those of the other folder",
        keeps: &[Keep { file: "crates/engine/src/cmd/place/document.rs", function: "placed_links", why: "it is the shared method" }],
        older: &[],
    },
    Row {
        // The modules below import the crate as `po`, and their child modules take the name from them.
        calls: &[
            "craft_pathops::area",
            "vectorcraft_effects::addons::halftone::po::area",
            "vectorcraft_effects::group::po::area",
            "vectorcraft_engine::cmd::buildcmds::po::area",
            "vectorcraft_engine::cmd::draw2::po::area",
            "vectorcraft_engine::cmd::pathops::po::area",
            "vectorcraft_engine::cmd::shaper::po::area",
            "vectorcraft_flatten::po::area",
            "vectorcraft_tools::builder::po::area",
            "vectorcraft_tools::draw2::po::area",
            "vectorcraft_tools::draw2::gesture::po::area",
        ],
        within: &["crates/", "apps/"],
        tests: false,
        instead: "`craft_pathops::try_area`, and decide what its error means here",
        reason: "`area` gives 0 for a path it cannot measure, which looks like a path without an area",
        keeps: &[],
        older: &[],
    },
    Row {
        calls: &["craft_pathops::trap_band", "vectorcraft_effects::group::po::trap_band", "vectorcraft_engine::cmd::pathops::po::trap_band"],
        within: &["crates/", "apps/"],
        tests: false,
        instead: "`craft_pathops::try_trap_band`, and decide what its error means here",
        reason: "`trap_band` gives no strip for shapes it cannot combine, which looks like shapes that need no trap",
        keeps: &[],
        older: &[],
    },
    Row {
        calls: &[".extras().clip_intersect", ".clips_by_overlap()"],
        within: &["crates/", "apps/"],
        tests: false,
        instead: "`Node::holds_clip_overlap()`, or `Node::clip_area` for the area",
        reason: "a group in the clipping path can clip to an overlap too, and its members then count by all that each of them covers",
        keeps: OVERLAP_KEEPS,
        older: &[],
    },
    Row {
        calls: &["id.strip_prefix(_).parse()"],
        within: &["crates/ui-egui/src/", "crates/ui-dialogs/src/"],
        tests: false,
        instead: "`vectorcraft_ui_dialogs::menus::run::slot_number` for the number at the end of a command's id",
        reason: "`parse` also takes `03` and `+3`, so an id that no command has runs the command with the number 3",
        keeps: &[],
        older: &[],
    },
];

/// The functions that read the overlap mark of a group: each looks at one group, or adds the area of each member.
const OVERLAP_KEEPS: &[Keep] = &[
    Keep { file: "crates/doc/src/node/clip.rs", function: "Node::clips_by_overlap", why: "it reads the mark of a group" },
    Keep { file: "crates/doc/src/node/clip.rs", function: "Node::holds_clip_overlap", why: "it is the shared method" },
    Keep { file: "crates/doc/src/node/clip.rs", function: "Node::clip_area", why: "it is the shared method" },
    Keep { file: "crates/doc/src/node/clip.rs", function: "Node::clip_outline_with", why: "it adds the region of each member" },
    Keep { file: "crates/doc/src/node/clip.rs", function: "Node::push_clip_regions", why: "it adds the region of each member" },
    Keep { file: "crates/doc/src/node/ops.rs", function: "Node::clip_box", why: "it adds the box of each member" },
    Keep { file: "crates/doc/src/symbols.rs", function: "SymbolBoxes::sort_sliced_clip", why: "it adds the parts of each member" },
    Keep { file: "crates/doc/src/pattern.rs", function: "overlap_member_bounds", why: "it adds the box of each member" },
    Keep { file: "crates/doc/src/text/wrap.rs", function: "push", why: "it adds each member that does not clip to an overlap" },
    Keep { file: "crates/doc/src/text/wrap.rs", function: "overlap_members", why: "it adds the area of each member" },
    Keep {
        file: "crates/doc/src/text/wrap.rs",
        function: "clipping_wrap_members",
        why: "an overlap inside another group is a wrap member of its own",
    },
    Keep { file: "crates/doc/src/text/wrap.rs", function: "overlaps_as_clip", why: "it asks each member outside a clip group" },
    Keep { file: "crates/doc/src/blend.rs", function: "matching_copy_points", why: "it compares the marks of two groups" },
    Keep { file: "crates/doc/src/blend.rs", function: "with_whole_overlaps", why: "it looks at each group in the key by itself" },
    Keep { file: "crates/doc/src/intertwine.rs", function: "Comparison::holds_alike", why: "it compares the marks of two groups" },
    Keep {
        file: "crates/effects/src/reshape.rs",
        function: "is_overlap_group",
        why: "the effects of a group reshape the overlap of its own members",
    },
    Keep {
        file: "crates/engine/src/cmd/effectcmd.rs",
        function: "clip_region_holds_plugin_effect",
        why: "it looks at the members of each group by itself",
    },
    Keep {
        file: "crates/engine/src/cmd/object/compound.rs",
        function: "release_clip",
        why: "it removes the mark of the clipping path that is released",
    },
    Keep {
        file: "crates/engine/src/cmd/typecmd.rs",
        function: "clipping_ancestor_reshapes_runs",
        why: "it looks at the effects of each group around the type by itself",
    },
    Keep { file: "crates/flatten/src/wraps.rs", function: "wraps_clip_region", why: "it looks at each member by itself" },
    Keep {
        file: "crates/render/src/fx/bounds.rs",
        function: "clipping_letters_box",
        why: "it asks for the overlaps of the members in the same condition",
    },
    Keep { file: "crates/tools/src/distort/perspective.rs", function: "MappedBounds::add_clip", why: "it adds the region of each member" },
];

/// The functions that copy with `Document::reid`: what each copies holds no connector whose objects are
/// copied with it.
const REID_KEEPS: &[Keep] = &[
    Keep { file: "crates/addons/src/cleanup/release.rs", function: "Release::split", why: "it copies one path for each subpath" },
    Keep { file: "crates/engine/src/cmd/addons/cleanup/text.rs", function: "replace_with_pieces", why: "it copies one type object" },
    Keep { file: "crates/engine/src/cmd/addons/pathtools.rs", function: "put_dashes", why: "it copies one path" },
    Keep { file: "crates/engine/src/cmd/addons/pathtools/bridge.rs", function: "bridge", why: "it copies one path" },
    Keep { file: "crates/engine/src/cmd/arrowheads.rs", function: "starter", why: "it copies a built-in arrowhead" },
    Keep { file: "crates/engine/src/cmd/bevels.rs", function: "starter", why: "it copies a built-in bevel" },
    Keep { file: "crates/engine/src/cmd/expand.rs", function: "baked_open_fill", why: "it copies the fill of one path" },
    Keep { file: "crates/engine/src/cmd/fileio/legacy_ai.rs", function: "separate_changed_clip", why: "it copies one clipping path" },
    Keep { file: "crates/engine/src/cmd/fileio/legacy_ai.rs", function: "clip_around_templates", why: "it copies one clipping path" },
    Keep {
        file: "crates/engine/src/cmd/fileio/legacy_ai/symbols.rs",
        function: "Placer::copy_art",
        why: "the older file that it writes has no connectors",
    },
    Keep {
        file: "crates/engine/src/cmd/fileio/outlines.rs",
        function: "TypeOutliner::brush",
        why: "it copies brush art into the document of a written file, which is not edited",
    },
    Keep { file: "crates/engine/src/cmd/object/compound.rs", function: "compound_release", why: "it copies one path for each subpath" },
    Keep { file: "crates/engine/src/cmd/place.rs", function: "build", why: "it copies the clipping path of a placed image" },
    Keep { file: "crates/engine/src/cmd/place/pictures.rs", function: "drawn", why: "it copies a picture of a placed file, which has no connectors" },
    Keep {
        file: "crates/engine/src/cmd/printadvanced.rs",
        function: "CharacterOutlines::replace_parts",
        why: "it copies art into the document of a print, which is not edited",
    },
    Keep { file: "crates/engine/src/cmd/rasterfx.rs", function: "rasterize_effect_image", why: "it copies one image" },
    Keep { file: "crates/engine/src/cmd/rasterfx.rs", function: "shared_raster", why: "it copies one image" },
    Keep { file: "crates/engine/src/cmd/typecmd.rs", function: "outline_runs_in_place", why: "it copies the outlines of type" },
    Keep { file: "crates/engine/src/cmd/typecmd.rs", function: "outline_reshaped_clip_in_place", why: "it copies the outlines of type" },
    Keep { file: "crates/engine/src/cmd/typecmd.rs", function: "outline_children", why: "it copies the art of a character" },
    Keep { file: "crates/flatten/src/analysis.rs", function: "Scratch::tiles_expanded", why: "it copies one object to measure it" },
    Keep { file: "crates/flatten/src/apply.rs", function: "take_hidden", why: "it copies a layer without its members" },
    Keep { file: "crates/flatten/src/apply.rs", function: "take_unflattened", why: "it copies a layer without its members" },
    Keep { file: "crates/flatten/src/outline.rs", function: "styled_copy", why: "it copies one path" },
    Keep { file: "crates/graph/src/labels.rs", function: "shadow_of", why: "it copies one shape that a graph draws" },
];

/// The keys that have only the color settings. What is kept under each does not change with the plug-ins or with the
/// black that the canvas shows, or the key has what changes it beside the color settings.
const COLOR_KEYS: &[Keep] = &[
    Keep { file: "crates/ui-dialogs/src/panels.rs", function: "color_key", why: "it is the key for colors without art" },
    Keep { file: "crates/ui-dialogs/src/panels.rs", function: "picture_key_of", why: "it is the shared method" },
    Keep { file: "crates/ui-dialogs/src/panels/color.rs", function: "printable_color", why: "it keeps colors" },
    Keep { file: "crates/ui-egui/src/canvas/task_bar/members.rs", function: "Shown::of", why: "the chips show a paint and no art" },
    Keep { file: "crates/ui-egui/src/dialogs/brush_options.rs", function: "PreviewDrawing::new", why: "it tells the profiles of a drawing apart" },
    Keep {
        file: "crates/ui-egui/src/dialogs/brush_options.rs",
        function: "PreviewDrawing::through",
        why: "it tells the profiles of a drawing apart",
    },
    Keep { file: "crates/ui-egui/src/dialogs/color_picker.rs", function: "ShownThrough::new", why: "it tells the profiles of a drawing apart" },
    Keep { file: "crates/ui-egui/src/dialogs/color_picker.rs", function: "draw_rows_in_print", why: "the rows show swatch colors" },
    Keep { file: "crates/ui-egui/src/dialogs/color_picker.rs", function: "follow_new_profiles", why: "it tells the profiles of a drawing apart" },
    Keep { file: "crates/ui-egui/src/dialogs/dimension.rs", function: "printed_picker_color", why: "it keeps colors" },
    Keep { file: "crates/ui-egui/src/dialogs/shapes.rs", function: "ArcPreviewPrefs::sync", why: "the picture is an arc with a fill and a stroke" },
    Keep { file: "crates/ui-egui/src/font_studio/import_fonts.rs", function: "Sized::revision", why: "it draws a glyph of a font" },
    Keep { file: "crates/ui-egui/src/font_studio/letter_grid.rs", function: "Request::revision", why: "it draws the outlines of a letter" },
    Keep { file: "crates/ui-egui/src/font_studio/preview_well.rs", function: "Request::revision", why: "it draws the outlines of letters" },
    Keep { file: "crates/ui-egui/src/panels.rs", function: "ProxyInputs::of", why: "the wells show a paint and no art" },
    Keep {
        file: "crates/ui-egui/src/panels/brushes.rs",
        function: "library_brushes",
        why: "`BrushPictures::revision` adds the plug-ins and the pure black",
    },
    Keep {
        file: "crates/ui-egui/src/panels/brushes.rs",
        function: "preview_key",
        why: "`BrushPictures::revision` adds the plug-ins and the pure black",
    },
    Keep { file: "crates/ui-egui/src/panels/gradient.rs", function: "memo_inputs", why: "it keeps the values of a gradient" },
    Keep { file: "crates/ui-egui/src/panels/gradient.rs", function: "preset_rows", why: "the faces show gradients" },
    Keep { file: "crates/ui-egui/src/panels/properties/appearance_section.rs", function: "RowInputs::of", why: "the chips show a paint and no art" },
    Keep { file: "crates/ui-egui/src/panels/separations.rs", function: "ink_point", why: "the plug-ins are in the key" },
    Keep { file: "crates/ui-egui/src/panels/separations.rs", function: "panel_plates", why: "it keeps the list of the plates" },
    Keep { file: "crates/ui-egui/src/panels/swatch_strip.rs", function: "display", why: "the chips show solid colors" },
    Keep {
        file: "crates/ui-egui/src/panels/swatches/libraries.rs",
        function: "SwatchLibraries::thumbs",
        why: "the library panel adds `picture_key()`",
    },
    Keep {
        file: "crates/ui-egui/src/panels/swatches/libraries.rs",
        function: "shown_source",
        why: "it keeps documents, whose pictures have keys of their own",
    },
    Keep { file: "crates/ui-egui/src/toolbar.rs", function: "ColorChips::of", why: "the chips show a color and a gradient" },
];

/// The captions that were placed by hand before their row.
const OLDER_CAPTIONS: &[Older] = &[
    Older { file: "crates/ui-egui/src/font_studio.rs", function: "captioned_number", places: 1 },
    Older { file: "crates/ui-egui/src/font_studio.rs", function: "captioned_slider", places: 1 },
    Older { file: "crates/ui-egui/src/font_studio/kerning_classes.rs", function: "pair_fields", places: 1 },
    Older { file: "crates/ui-egui/src/font_studio/vertical_writing.rs", function: "glyph_fields", places: 1 },
    Older { file: "crates/ui-egui/src/font_studio/window.rs", function: "Contents::spacing", places: 1 },
];

/// Fails when code goes around a shared method, or a function that keeps a direct call no longer has it.
/// `files` are the Rust files of the repository. The rows are about the repository that has the table, so the
/// check passes in one without it, such as the repository of a test.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    if !files.iter().any(|path| path == TABLE) {
        return Ok(());
    }
    check_rows(root, files, ROWS)
}

/// [`check`] with the table `rows`.
fn check_rows(root: &Path, files: &[String], rows: &[Row]) -> Result<(), String> {
    let covered: Vec<&String> = files.iter().filter(|path| rows.iter().any(|row| row.covers(path))).collect();
    let mut found: Vec<Direct> = parallel::map(&covered, |path| read_small(root, path).map_or(vec![], |src| direct_calls(rows, path, &src, &[])))
        .into_iter()
        .flatten()
        .collect();
    let mut paths: Vec<String> = found.iter().map(|direct| direct.path.clone()).collect();
    paths.dedup();
    if !paths.is_empty() {
        // A `cfg` on the `mod` of a file is in another file, so those files are read again with it.
        let read = cached_read(|path| read_small(root, path));
        let cfgs = module_cfgs(&paths, &read, &with_root_routes(discover_path_overrides(root, None, &read)?, files));
        found.retain(|direct| !cfgs.contains_key(&direct.path));
        found.extend(cfgs.iter().flat_map(|(path, preds)| read(path).map_or(vec![], |src| direct_calls(rows, path, &src, preds))));
        found.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    }
    let problems = problems(rows, &found);
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

/// A call that goes around the method of a row.
#[derive(Debug, PartialEq, Eq)]
struct Direct {
    /// The index of the row.
    row: usize,
    call: &'static str,
    path: String,
    line: usize,
    /// The function that it is in; empty outside of one.
    function: String,
}

impl Direct {
    fn is_kept(&self, rows: &[Row]) -> bool {
        rows[self.row].keeps.iter().any(|keep| self.is_in(keep))
    }

    fn is_in(&self, keep: &Keep) -> bool {
        self.path == keep.file && self.function == keep.function
    }
}

impl Row {
    fn covers(&self, path: &str) -> bool {
        self.within.iter().any(|start| path.starts_with(start))
    }
}

/// The entry of [`Row::older`] for the function of `direct`, and how many of the row's calls it has now.
fn older_entry<'a>(rows: &'a [Row], found: &[Direct], direct: &Direct) -> Option<(&'a Older, usize)> {
    let older = rows[direct.row].older.iter().find(|older| direct.path == older.file && direct.function == older.function)?;
    Some((older, older.count(direct.row, found)))
}

impl Older {
    /// How many calls of the row `row` the function has.
    fn count(&self, row: usize, found: &[Direct]) -> usize {
        found.iter().filter(|direct| direct.row == row && direct.path == self.file && direct.function == self.function).count()
    }
}

/// A line for each direct call that no row keeps or has as an older one, for each entry that keeps nothing and
/// for each number of older calls that is too high.
fn problems(rows: &[Row], found: &[Direct]) -> Vec<String> {
    let mut problems: Vec<String> = found
        .iter()
        .filter(|direct| !direct.is_kept(rows))
        .filter_map(|direct| {
            let older = match older_entry(rows, found, direct) {
                Some((older, count)) if count <= older.places => return None,
                Some((older, count)) => format!(" ({count} in this function, {} of them older than the rule)", older.places),
                None => String::new(),
            };
            let Row { instead, reason, .. } = &rows[direct.row];
            let place = if direct.function.is_empty() { String::new() } else { format!(" in `{}`", direct.function) };
            Some(format!("{}:{}: [shared-method]{place}: `{}`{older}: use {instead}: {reason}", direct.path, direct.line, direct.call))
        })
        .collect();
    if !problems.is_empty() {
        problems.push(format!("shared-method: a function that has to keep the direct call goes into `keeps` of the row in {TABLE}, with the reason"));
    }
    for (index, row) in rows.iter().enumerate() {
        for keep in row.keeps.iter().filter(|keep| !found.iter().any(|direct| direct.row == index && direct.is_in(keep))) {
            let calls = row.calls.join("`, `");
            problems.push(format!(
                "{TABLE}: [shared-method] `{}` of {} no longer has `{calls}`: remove its entry ({})",
                keep.function, keep.file, keep.why
            ));
        }
        for older in row.older {
            let count = older.count(index, found);
            if count < older.places {
                let change = if count == 0 { "remove its entry".to_owned() } else { format!("lower its number to {count}") };
                problems.push(format!(
                    "{TABLE}: [shared-method] `{}` of {} has {count} of the {} older places with `{}`: {change}",
                    older.function,
                    older.file,
                    older.places,
                    row.calls.join("`, `")
                ));
            }
        }
    }
    problems
}

/// What a text of [`Row::calls`] names.
enum Call {
    Path(Vec<&'static str>),
    /// A type whose literal takes its other fields from `Default::default()`.
    Filled(Vec<&'static str>),
    /// A name, and the number of arguments when the text gives one.
    Method(&'static str, Option<usize>),
    Field(Vec<&'static str>),
    /// A field of any value that is not assigned.
    Read(&'static str),
    Assigned(Vec<&'static str>),
    /// The name of the widget that draws the caption.
    Caption(&'static str),
    /// The name of the text whose end is parsed.
    ParsedEnd(&'static str),
}

impl Call {
    fn of(text: &'static str) -> Call {
        if let Some(name) = text.strip_suffix(".strip_prefix(_).parse()") {
            return Call::ParsedEnd(name);
        }
        if let Some(fields) = text.strip_suffix(" =") {
            return Call::Assigned(fields.split('.').collect());
        }
        if let Some(widget) = text.strip_suffix("::new(caption) before its control") {
            return Call::Caption(widget);
        }
        if let Some(path) = text.strip_suffix(" { ..Default::default() }") {
            return Call::Filled(path.split("::").collect());
        }
        match text.strip_prefix('.').and_then(|call| call.strip_suffix(')')).and_then(|call| call.split_once('(')) {
            Some((name, "")) => Call::Method(name, None),
            Some((name, arguments)) => Call::Method(name, Some(arguments.split(", ").count())),
            None => match text.strip_prefix('.') {
                Some(field) if !field.contains('.') => Call::Read(field),
                _ if text.contains('.') => Call::Field(text.split('.').collect()),
                _ => Call::Path(text.split("::").collect()),
            },
        }
    }

    /// The names that a file with the call holds.
    fn names(&self) -> Vec<&'static str> {
        match self {
            // The function of a type comes with the type, which has a capital: `egui::Grid::new`.
            Call::Path(path) => match path.as_slice() {
                [.., owner, name] if owner.starts_with(|c: char| c.is_ascii_uppercase()) => vec![owner, name],
                path => path.last().copied().into_iter().collect(),
            },
            Call::Filled(path) => path.last().copied().into_iter().collect(),
            Call::Method(name, _) | Call::Caption(name) | Call::Read(name) => vec![name],
            Call::ParsedEnd(name) => vec![name, "parse"],
            Call::Field(fields) | Call::Assigned(fields) => {
                fields.iter().map(|field| field.trim_end_matches("()")).filter(|field| !field.is_empty()).collect()
            }
        }
    }

    /// The offsets of the call, combined across shipped builds when `cfgs` is given. `instead` is
    /// [`Row::instead`].
    fn places(&self, file: &File, m: &[u8], functions: &[Callable], cfgs: Option<&[CfgSpan]>, instead: &str) -> Vec<usize> {
        let named = |m: &[u8], target: &[&str]| {
            Names { m, functions, instead, module: file_module(file.path), imports: imports(m), followed: RefCell::default() }.uses(target)
        };
        let uses = |m: &[u8]| match self {
            Call::Path(target) => named(m, target),
            Call::Filled(target) => named(m, target).into_iter().filter(|&at| is_filled(m, at)).collect(),
            Call::Method(name, count) => {
                let has_count = |at: usize| count.is_none_or(|count| arguments(m, at).len() == count);
                words(m, name.as_bytes(), 0, m.len()).into_iter().filter(|&at| is_method_call(m, name, at) && has_count(at)).collect()
            }
            Call::Caption(widget) => captions(m, file.src, widget),
            Call::Field(fields) => fields_that(m, fields, is_field),
            Call::Read(field) => fields_that(m, &["", field], is_read),
            Call::Assigned(fields) => fields_that(m, fields, is_assigned),
            Call::ParsedEnd(name) => words(m, b"parse", 0, m.len()).into_iter().filter(|&at| parses_end(m, name, at)).collect(),
        };
        let Some(cfgs) = cfgs else { return uses(m) };
        let places: BTreeSet<usize> = builds(m, cfgs).flat_map(|code| uses(&code)).collect();
        places.into_iter().collect()
    }
}

/// The calls in one file that go around a method of `rows`. `preds` are the `cfg` predicates that its module
/// inherits.
fn direct_calls(rows: &[Row], path: &str, src: &str, preds: &[String]) -> Vec<Direct> {
    let named = |call: &Call| call.names().iter().all(|name| contains(src.as_bytes(), name.as_bytes()));
    let asked: Vec<(usize, &'static str, Call)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.covers(path))
        .flat_map(|(index, row)| row.calls.iter().map(move |&text| (index, text, Call::of(text))))
        .filter(|(_, _, call)| named(call))
        .collect();
    if asked.is_empty() {
        return vec![];
    }
    let file = File::new(path, src);
    let code = shipped(&file, preds);
    let functions = callables(&file.m);
    let mut cfgs = cfg_spans_of(&file.m, file.src, true);
    cfgs.extend(preds.iter().cloned().map(|pred| CfgSpan { pred, at: 0, end: 0, span: (0, file.m.len()) }));
    let mut found = vec![];
    for (row, text, call) in asked {
        let (m, cfgs) = if rows[row].tests { (Some(&file.m), None) } else { (code.as_ref(), Some(cfgs.as_slice())) };
        let Some(m) = m else { continue };
        found.extend(call.places(&file, m, &functions, cfgs, rows[row].instead).into_iter().map(|at| Direct {
            row,
            call: text,
            path: path.to_owned(),
            line: file.lines.of(at),
            function: function_around(&functions, at).map(|own| full_name(&file.m, own)).unwrap_or_default(),
        }));
    }
    found
}

/// The name of a function with its inline modules and the type of its `impl`.
fn full_name(m: &[u8], own: &Callable) -> String {
    let mut path = inline_modules(m, own.span.0);
    path.extend(impl_head(m, own.span.0).map(|head| type_path(m, head)));
    path.push(own.name.clone());
    path.join("::")
}

/// The innermost function that has `at` in its body.
fn function_around(all: &[Callable], at: usize) -> Option<&Callable> {
    all.iter().filter(|own| own.scope.is_none() && own.body.0 <= at && at <= own.body.1).max_by_key(|own| own.body.0)
}

/// The path that ends with the `name` at `at`, with whitespace around its `::` or without, and whether it
/// starts with a `::`. The path of an item of a type, `<T>::name`, starts with an empty name.
fn path_to(m: &[u8], name: &str, at: usize) -> (Vec<String>, bool) {
    let (mut path, mut end) = (vec![name.to_owned()], at);
    while let Some(before) = m[..end].trim_ascii_end().strip_suffix(b"::") {
        let owner = before.trim_ascii_end();
        let len = owner.iter().rev().take_while(|&&c| is_ident(c)).count();
        let part = norm(&owner[owner.len() - len..]);
        if KEYWORDS.contains(&part.as_str()) || len == 0 && !ends_in_angles(m, owner.len()) {
            return (path, true);
        }
        path.insert(0, part);
        if len == 0 {
            break;
        }
        end = owner.len() - len;
    }
    (path, false)
}

/// Whether the `>` before `end` closes an angle group at the same delimiter depth.
fn ends_in_angles(m: &[u8], end: usize) -> bool {
    let code = &m[..end];
    if !code.ends_with(b">") || code.ends_with(b"=>") || code.ends_with(b"->") {
        return false;
    }
    let scope = enclosing_open(code, end - 1);
    let start = scope.map_or(0, |open| open + 1);
    (start..end - 1)
        .rev()
        .any(|open| code[open] == b'<' && opens_angle(&code[..open]) && angle_end(m, open) == end && enclosing_open(code, open) == scope)
}

/// Whether the type named at `at` starts a literal that takes its other fields from `Default::default()`.
fn is_filled(m: &[u8], at: usize) -> bool {
    let open = skip_ws(m, at + m[at..].iter().take_while(|&&c| is_ident(c)).count());
    let close = matching(m, open).filter(|_| m[open] == b'{');
    close.is_some_and(|close| {
        let fields = norm(&m[open + 1..close]);
        fields.strip_suffix("Default::default()").is_some_and(|start| {
            ["..", "..std::default::", "..::std::default::", "..core::default::", "..::core::default::"].into_iter().any(|path| start.ends_with(path))
        })
    })
}

/// The code before `at` up to the dot of a field or a method; `None` when no dot is before `at`.
fn before_dot(m: &[u8], at: usize) -> Option<&[u8]> {
    m[..at].trim_ascii_end().strip_suffix(b".").filter(|before| !before.ends_with(b"."))
}

fn is_method_call(m: &[u8], name: &str, at: usize) -> bool {
    before_dot(m, at).is_some() && m.get(skip_turbofish(m, skip_ws(m, at + name.len()))) == Some(&b'(')
}

/// Whether the `parse` at `at` is a call that reads what the text `name` has after its start: `name.strip_prefix(…)?.parse()`,
/// `name[n..].parse()`, or a call on a local whose `let`, or the call with its closure, cuts off the start.
fn parses_end(m: &[u8], name: &str, at: usize) -> bool {
    if !is_method_call(m, "parse", at) {
        return false;
    }
    let (from, end) = receiver(m, at);
    if cuts_start(m, name, (from, end)) {
        return true;
    }
    let len = m[from..end].iter().take_while(|&&c| is_ident(c)).count();
    let local = &m[from..from + len];
    if local.is_empty() {
        return false;
    }
    let scopes = binders(m);
    let (closure, own) = (scopes.closure_at(local, from), scopes.let_at(local, from, &|_| true));
    // The later one is the nearer one.
    match closure.max(own) {
        Some(open) if closure == Some(open) => cuts_start(m, name, (statement_start(m, 0, open), open)),
        Some(start) => {
            let value_end = (start..from).find(|&i| matches!(m[i], b';' | b'{')).unwrap_or(from);
            cuts_start(m, name, (start, value_end))
        }
        None => false,
    }
}

/// Whether the code `from..to` has `name.strip_prefix(…)` or `name[n..]`.
fn cuts_start(m: &[u8], name: &str, (from, to): (usize, usize)) -> bool {
    words(m, name.as_bytes(), from, to).into_iter().any(|at| {
        let next = skip_ws(m, at + name.len());
        match m.get(next) {
            Some(b'.') => {
                let method = skip_ws(m, next + 1);
                m[method..].starts_with(b"strip_prefix") && is_method_call(m, "strip_prefix", method)
            }
            Some(b'[') => matching(m, next).is_some_and(|close| m[..close].trim_ascii_end().ends_with(b"..")),
            _ => false,
        }
    })
}

/// Where the last of `fields` is in the code and `is` says yes to it.
fn fields_that(m: &[u8], fields: &[&str], is: fn(&[u8], &[&str], usize) -> bool) -> Vec<usize> {
    let Some(field) = fields.last() else { return vec![] };
    words(m, field.as_bytes(), 0, m.len()).into_iter().filter(|&at| is(m, fields, at)).collect()
}

/// Whether the last of `fields`, at `at`, is a field of the ones before it, and no method.
fn is_field(m: &[u8], fields: &[&str], at: usize) -> bool {
    let Some((last, owners)) = fields.split_last() else { return false };
    m.get(skip_turbofish(m, skip_ws(m, at + last.len()))) != Some(&b'(') && is_of_owners(m, owners, at)
}

/// [`is_field`] without an assignment to the field. `&mut` of it counts.
fn is_read(m: &[u8], fields: &[&str], at: usize) -> bool {
    let Some(last) = fields.last() else { return false };
    // An `=` after a bracket is for what the brackets hold.
    let closes = matches!(m.get(skip_ws(m, at + last.len())), Some(b')' | b']'));
    is_field(m, fields, at) && (closes || !is_assigned(m, fields, at)) && !in_assigned_brackets(m, at)
}

/// Whether `at` is in parentheses, a tuple or an array that is assigned to: `(d.a, [d.b, d.c]) = value;`.
fn in_assigned_brackets(m: &[u8], at: usize) -> bool {
    let mut inside = at;
    while let Some(open) = enclosing_open(m, inside).filter(|&open| matches!(m[open], b'(' | b'[')) {
        // The arguments of a call and an index are read: `*slot(d.a) = 1;`. A tuple can follow a block.
        let head = m[..open].trim_ascii_end();
        if has_left(m, open) && !head.ends_with(b"}") || ends_in_angles(m, head.len()) {
            return false;
        }
        let Some(close) = matching(m, open) else { return false };
        if assigns(m, skip_ws(m, close + 1)) {
            return true;
        }
        inside = open;
    }
    false
}

/// Whether the last of `fields`, at `at`, is assigned.
fn is_assigned(m: &[u8], fields: &[&str], at: usize) -> bool {
    let Some((last, owners)) = fields.split_last() else { return false };
    let mut next = skip_ws(m, at + last.len());
    // `(app.ui.status) = text;`
    while m.get(next) == Some(&b')') {
        next = skip_ws(m, next + 1);
    }
    assigns(m, next) && is_of_owners(m, owners, at)
}

/// Whether an assignment starts at `at`: `=`, or `+=`, `|=` and the like.
fn assigns(m: &[u8], at: usize) -> bool {
    // A shift has two characters before the `=`.
    let operator = m[at.min(m.len())..].iter().take(2).take_while(|c| b"+-*/%&|^<>".contains(c)).count();
    is_assignment(m, at) || (operator == 1 && !matches!(m[at], b'<' | b'>') || operator == 2) && m.get(at + operator) == Some(&b'=')
}

/// Whether the field at `at` is reached through `owners`, each a field, or a call with `()`, of the one
/// before it.
fn is_of_owners(m: &[u8], owners: &[&str], at: usize) -> bool {
    let mut own = at;
    owners.iter().rev().all(|owner| {
        if owner.is_empty() {
            return before_dot(m, own).is_some();
        }
        let Some(mut before) = before_dot(m, own).map(<[u8]>::trim_ascii_end) else { return false };
        if let Some(method) = owner.strip_suffix("()") {
            let close = before.len().saturating_sub(1);
            let Some(open) = before.ends_with(b")").then(|| enclosing_open(before, close)).flatten() else { return false };
            before = m[..open].trim_ascii_end();
            if m[open] != b'(' || !ends_with_word(before, method) {
                return false;
            }
            own = before.len() - method.len();
            return true;
        }
        while before.ends_with(b")") {
            let close = before.len() - 1;
            let Some(open) = enclosing_open(before, close).filter(|&open| m[open] == b'(') else { return false };
            let head = m[..open].trim_ascii_end();
            if has_left(m, open) || head.ends_with(b"!") || ends_in_angles(m, head.len()) {
                return false;
            }
            before = m[..close].trim_ascii_end();
        }
        if !ends_with_word(before, owner) {
            return false;
        }
        own = before.len() - owner.len();
        true
    })
}

/// The names that a file imports and the module that the file is.
struct Names<'a> {
    m: &'a [u8],
    functions: &'a [Callable],
    /// The text that names the shared method, with its path between backticks.
    instead: &'a str,
    module: Vec<String>,
    imports: Vec<Import>,
    /// The paths followed so far for the target of [`Self::uses`], with where each led. Modules that
    /// import each other with `*` come back to the same paths.
    followed: RefCell<HashMap<Step, bool>>,
}

/// A path to follow, as [`Names::leads`] takes it: the path, where it is written, how many more imports
/// it may be followed through, and whether it can come through a `*` import.
type Step = (Vec<String>, usize, usize, bool);

impl Names<'_> {
    /// Where the code names the function or the constant `target`, apart from its declaration and imports.
    fn uses(&self, target: &[&str]) -> Vec<usize> {
        self.followed.borrow_mut().clear();
        let Some(&last) = target.last() else { return vec![] };
        // An import can rename what another one renamed.
        let mut names = BTreeSet::from([last]);
        loop {
            let renamed = self.imports.iter().filter(|i| i.path.last().is_some_and(|last| names.contains(last.as_str())));
            let more: Vec<&str> = renamed.map(|i| i.name.as_str()).filter(|name| *name != "*" && !names.contains(name)).collect();
            if more.is_empty() {
                break;
            }
            names.extend(more);
        }
        let places = names.into_iter().flat_map(|name| words(self.m, name.as_bytes(), 0, self.m.len()).into_iter().map(move |at| (at, name)));
        let mut uses: Vec<usize> = places.filter(|&(at, name)| self.is_use(name, at, target)).map(|(at, _)| at).collect();
        uses.sort_unstable();
        uses
    }

    fn is_use(&self, name: &str, at: usize, target: &[&str]) -> bool {
        let m = self.m;
        let before = m[..at].trim_ascii_end();
        let next = skip_ws(m, at + name.len());
        let after = &m[next.min(m.len())..];
        // A field, a method, a lifetime, a declaration, a macro, the name of a field or a module before a `::`.
        let of_a_value = before.ends_with(b".") && !before.ends_with(b"..");
        let declared =
            ["fn", "mod", "const", "static", "struct", "enum", "trait", "type", "let", "mut"].iter().any(|word| ends_with_word(before, word));
        let is_macro = after.starts_with(b"!") && !after.starts_with(b"!=");
        let goes_on = after.starts_with(b":") && skip_turbofish(m, next) == next;
        let imported = self.imports.iter().any(|i| i.span.0 < at && at < i.span.1);
        if of_a_value || before.ends_with(b"'") || declared || is_macro || goes_on || imported {
            return false;
        }
        let (path, absolute) = path_to(m, name, at);
        if absolute {
            return path == target;
        }
        if path.len() == 1 && binders(m).let_declares(name.as_bytes(), at) {
            return false;
        }
        (path.len() > 1 || !self.is_local(name, at)) && self.leads(&path, at, target, STEPS, true)
    }

    /// Whether `name` at `at` is a local or a parameter.
    fn is_local(&self, name: &str, at: usize) -> bool {
        let given = |own: &Callable| {
            let list = parameter_list(self.m, own).map_or(vec![], |list| param_spans(self.m, list));
            list.into_iter().any(|(from, to)| pattern_binds(self.m, name.as_bytes(), from, to))
        };
        shadow_binding(self.m, name, at).is_some() || function_around(self.functions, at).is_some_and(given)
    }

    /// Whether `path`, written at `at`, names `target`. With `globs`, it can also come through a `*` import.
    fn leads(&self, path: &[String], at: usize, target: &[&str], steps: usize, globs: bool) -> bool {
        let step = (path.to_vec(), at, steps, globs);
        if let Some(&led) = self.followed.borrow().get(&step) {
            return led;
        }
        let led = self.leads_on(path, at, target, steps, globs);
        self.followed.borrow_mut().insert(step, led);
        led
    }

    /// [`Self::leads`] of a path that was not followed yet.
    fn leads_on(&self, path: &[String], at: usize, target: &[&str], steps: usize, globs: bool) -> bool {
        let (Some((first, rest)), Some(steps)) = (path.split_first(), steps.checked_sub(1)) else { return false };
        let mut module = self.module_at(at);
        match first.as_str() {
            "crate" => return self.is_item([&self.module[..1], rest].concat(), target, steps),
            "self" | "super" => {
                let ups = path.iter().take_while(|part| *part == "self" || *part == "super").count();
                for _ in path[..ups].iter().filter(|part| *part == "super") {
                    module.pop();
                }
                return self.is_item([&module, &path[ups..]].concat(), target, steps);
            }
            _ => {}
        }
        let named: Vec<&Import> = self.imports.iter().filter(|i| &i.name == first && self.sees(at, i)).collect();
        // The import of the innermost block hides the ones around it.
        let declared = self.declared(first, at, !rest.is_empty());
        // An item that a block inside of that one declares hides the import.
        let is_seen = |block: &Option<usize>| declared.is_none_or(|(start, _)| start <= start_of(*block));
        if let Some(block) = named.iter().map(|i| i.block).max().filter(is_seen) {
            // A `*` import of a block inside of that one comes first.
            if globs && let Some(led) = self.through_globs(path, at, Some(start_of(block)), target, steps) {
                return led;
            }
            return named.into_iter().filter(|i| i.block == block).any(|i| {
                let full = [&i.path, rest].concat();
                // The path in `use craft_doc;` starts at the crate, and so does the one in `use ::craft_doc::Limits;`.
                if i.absolute || i.path.first() == Some(first) { full == target } else { self.leads(&full, i.span.0, target, steps, false) }
            });
        }
        // A type or a value of a block is no item of the module. A `mod` of a block can import the target.
        let is_of_a_block = declared.is_some_and(|(start, own)| {
            !ends_with_word(self.m[..own].trim_ascii_end(), "mod")
                && start.checked_sub(1).is_some_and(|open| inline_module_name(&self.m[..open]).is_none())
        });
        // A module of that name hides the crate from a path without a leading `::`.
        if path == target && declared.is_none() {
            return true;
        }
        // An item hides what a `*` brings into its own block and into the ones around it.
        let led = globs.then(|| self.through_globs(path, at, declared.map(|(start, _)| start), target, steps)).flatten();
        led.unwrap_or_else(|| !is_of_a_block && self.is_item([&module, path].concat(), target, steps))
    }

    /// Whether the innermost `*` import that has the first name of `path` leads it to `target`, among those that
    /// the code at `at` sees in a block that starts after `start`, if one is given. `None` when no `*` is known
    /// to have the name: the rule does not read other files, so it knows the target and the shared method.
    fn through_globs(&self, path: &[String], at: usize, start: Option<usize>, target: &[&str], steps: usize) -> Option<bool> {
        let is_inside = |i: &&Import| i.name == "*" && start.is_none_or(|start| start < start_of(i.block)) && self.sees(at, i);
        let found = self.imports.iter().filter(is_inside).filter_map(|i| {
            let full = [&i.path, path].concat();
            let led = if i.absolute { full == target } else { self.leads(&full, i.span.0, target, steps, false) };
            let is_shared = || self.instead.split('`').any(|name| name == full[..=i.path.len()].join("::"));
            (led || is_shared()).then(|| (start_of(i.block), led))
        });
        found.max().map(|(_, led)| led)
    }

    /// Whether the path `full`, which starts at the crate, names `target`, itself or through an import of a
    /// module of this file. What the module declares or imports by name hides what a `*` brings in.
    fn is_item(&self, full: Vec<String>, target: &[&str], steps: usize) -> bool {
        full == target
            || self.imports.iter().filter(|i| self.is_of_a_module(i)).any(|i| {
                let (from, module) = (i.span.0, self.module_at(i.span.0));
                let Some(inside) = full.strip_prefix(module.as_slice()) else { return false };
                let Some((first, rest)) = inside.split_first() else { return false };
                let leads = |rest: &[String]| {
                    let through = [&i.path, rest].concat();
                    if i.absolute { through == target } else { self.leads(&through, from, target, steps, false) }
                };
                if *first == i.name {
                    return leads(rest);
                }
                i.name == "*"
                    && leads(inside)
                    && self.declared(first, from, !rest.is_empty()).is_none()
                    && !self.imports.iter().any(|named| named.name == *first && self.is_of_a_module(named) && self.module_at(named.span.0) == module)
            })
    }

    /// The path of the module around `at`.
    fn module_at(&self, at: usize) -> Vec<String> {
        [self.module.clone(), inline_modules(self.m, at)].concat()
    }

    /// Whether the code at `at` sees the import: it is in the same block or module, or in a block of it.
    fn sees(&self, at: usize, import: &Import) -> bool {
        let encloses = |open: usize| open < at && matching(self.m, open).is_some_and(|close| at < close);
        import.block.is_none_or(encloses) && self.module_at(at) == self.module_at(import.span.0)
    }

    /// Whether the import is not inside a function.
    fn is_of_a_module(&self, import: &Import) -> bool {
        import.block.is_none_or(|open| inline_module_name(&self.m[..open]).is_some())
    }

    /// Where the innermost block or generic parameter list starts that declares an item or a parameter `name`
    /// which the code at `at` sees, as [`start_of`] gives it, and where the name is in the declaration. It is a
    /// type or a module when the path `goes_on` after the name, and a value when it does not.
    fn declared(&self, name: &str, at: usize, goes_on: bool) -> Option<(usize, usize)> {
        let m = self.m;
        let module = self.module_at(at);
        let is_declared = |own: usize| if goes_on { declares_type(m, own) } else { declares_value(m, name, own) };
        let block = |own: usize| {
            let Some((open, start)) = enclosing_block(m, own) else { return Some(start_of(None)) };
            let is_seen = open < at && matching(m, open).is_some_and(|close| at < close);
            // `Self::` leads to an item of an `impl` or a trait, the name alone does not.
            (is_seen && associated_item_header(&m[start..open]).is_none()).then_some(start_of(Some(open)))
        };
        let places = words(m, name.as_bytes(), 0, m.len());
        // Most names are in no generic parameter list, which is found by reading the code around `at`.
        let in_a_list = places.iter().any(|&own| {
            let before = m[..own].trim_ascii_end();
            matches!(before.last(), Some(b'<' | b',' | b']' | b'#')) || ends_with_word(before, "const")
        });
        let generic = in_a_list.then(|| self.generic_parameter(name, at, goes_on)).flatten().filter(|&(_, own)| self.module_at(own) == module);
        let own = places.into_iter().filter(|&own| is_declared(own) && self.module_at(own) == module);
        own.filter_map(|own| Some((block(own)?, own))).chain(generic).max()
    }

    /// The generic parameter `name` of a function, an `impl` or a trait around `at`, as [`Self::declared`]
    /// gives it: a type when the path `goes_on` after the name, and a constant when it does not.
    fn generic_parameter(&self, name: &str, at: usize, goes_on: bool) -> Option<(usize, usize)> {
        let m = self.m;
        let around = self.functions.iter().filter(|own| own.scope.is_none() && own.span.0 < at && at <= own.span.1);
        let of_functions = around.filter_map(|own| generic_span(m, skip_ws(m, own.span.0 + "fn".len()) + own.name.len(), own.body.0));
        let blocks = std::iter::successors(Some(at), |&inside| enclosing_block(m, inside).map(|(open, _)| open));
        let of_types = blocks.filter_map(|inside| associated_generics(m, inside));
        let place = |list: (usize, usize)| Some((start_of(Some(list.0)), generic_place(m, list, name.as_bytes(), !goes_on)?));
        of_functions.chain(of_types).filter_map(place).max()
    }
}

/// Where the code in the braces that open at `block` starts, or the code of the file for `None`.
fn start_of(block: Option<usize>) -> usize {
    block.map_or(0, |open| open + 1)
}

/// Whether the name at `own` is the one that a type or a module gets there.
fn declares_type(m: &[u8], own: usize) -> bool {
    let before = m[..own].trim_ascii_end();
    ["mod", "struct", "enum", "union", "trait", "type"].iter().any(|word| ends_with_word(before, word))
}

/// Whether the `name` at `own` is the one that a function, a constant or a constructor gets there.
fn declares_value(m: &[u8], name: &str, own: usize) -> bool {
    let before = m[..own].trim_ascii_end();
    let after = m[own + name.len()..].trim_ascii_start();
    // The `const` of a generic parameter (`fn rows<const N: usize>`) declares nothing around its item.
    let is_const = ends_with_word(before, "const") && !matches!(before[..before.len() - "const".len()].trim_ascii_end().last(), Some(b'<' | b','));
    ends_with_word(before, "fn")
        || after.starts_with(b":")
            && (is_const
                || ends_with_word(before, "static")
                || before.strip_suffix(b"mut").is_some_and(|before| ends_with_word(before.trim_ascii_end(), "static")))
        || ends_with_word(before, "struct") && matches!(after.first(), Some(b'(' | b';'))
}

/// The path of the module that the file at `path` is: `vectorcraft_engine::cmd::fileio` for
/// `crates/engine/src/cmd/fileio.rs`.
fn file_module(path: &str) -> Vec<String> {
    let folder = crate_of(path);
    let name = folder.strip_prefix("crates/").map_or_else(|| folder.trim_start_matches("apps/").to_owned(), |name| format!("vectorcraft_{name}"));
    let inside = path.strip_prefix(&format!("{folder}/src/")).unwrap_or_default();
    let inside = inside.strip_suffix(".rs").unwrap_or(inside);
    let mut module = vec![name.replace('-', "_")];
    module.extend(inside.split('/').filter(|part| !part.is_empty()).map(str::to_owned));
    if module.len() > 1 && (module.last().is_some_and(|last| last == "mod") || matches!(inside, "lib" | "main")) {
        module.pop();
    }
    module
}

#[cfg(test)]
mod tests {
    use super::super::{git, run};
    use super::{Call, Direct, Keep, Older, Row, TABLE, check, check_rows, direct_calls, is_ident, problems};

    const ROWS: &[Row] = &[
        Row {
            calls: &[".ui.status ="],
            within: &["crates/ui-egui/"],
            tests: false,
            instead: "`status(text)`",
            reason: "it counts the message",
            keeps: &[Keep { file: "crates/ui-egui/src/app.rs", function: "App::status", why: "it is the shared method" }],
            older: &[],
        },
        Row {
            calls: &["craft_doc::layer", "vectorcraft_doc::pixels::MAX"],
            within: &["crates/"],
            tests: false,
            instead: "`Layers`",
            reason: "it reads the list once",
            keeps: &[],
            older: &[],
        },
        Row {
            calls: &[".guess()", "r.limit =", "host.show"],
            within: &["crates/doc/"],
            tests: true,
            instead: "`format`",
            reason: "it reads every format",
            keeps: &[],
            older: &[],
        },
    ];

    /// The row for layouts, with two older places in `form`.
    const LAYOUT: &[Row] = &[Row {
        calls: &[
            "Text::new(caption) before its control",
            "egui::Grid::new",
            ".columns(_, _)",
            ".columns_const()",
            "egui::Ui::columns",
            "egui::Ui::columns_const",
        ],
        within: &["crates/ui-egui/"],
        tests: false,
        instead: "`Field`",
        reason: "it lines up",
        keeps: &[],
        older: &[Older { file: "crates/ui-egui/src/form.rs", function: "form", places: 2 }],
    }];

    /// The line of each hit in `src` at `path`.
    fn lines(path: &str, src: &str) -> Vec<usize> {
        direct_calls(ROWS, path, src, &[]).iter().map(|direct| direct.line).collect()
    }

    fn has_call_form(text: &'static str) -> bool {
        fn ident(name: &str) -> bool {
            name.as_bytes().first().is_some_and(|&c| c.is_ascii_alphabetic() || c == b'_') && name.bytes().all(is_ident)
        }
        match Call::of(text) {
            Call::Path(parts) | Call::Filled(parts) => parts.into_iter().all(ident),
            Call::Method(name, count) => ident(name) && count.is_none_or(|count| text.ends_with(&format!("({})", vec!["_"; count].join(", ")))),
            Call::Caption(name) | Call::Read(name) | Call::ParsedEnd(name) => ident(name),
            Call::Field(fields) | Call::Assigned(fields) => {
                let named = fields.strip_prefix(&[""]).unwrap_or(&fields);
                // The last one is the field, and each one before it can be a call.
                named
                    .split_last()
                    .is_some_and(|(field, owners)| ident(field) && owners.iter().all(|owner| ident(owner.strip_suffix("()").unwrap_or(owner))))
            }
        }
    }

    #[test]
    fn the_table_uses_the_documented_call_forms() {
        for row in super::ROWS {
            for &call in row.calls {
                assert!(has_call_form(call), "{call}");
            }
        }
    }

    #[test]
    fn malformed_call_forms_are_rejected() {
        let (caption, filled, parsed) = ("Text::new(caption) before its control", "a::B { ..Default::default() }", "a.strip_prefix(_).parse()");
        for valid in
            ["a::b::name", ".guess()", ".guess(_)", ".guess(_, _)", "a.b", ".a.b", ".a().b", ".b", "a.b =", ".a.b =", ".b =", caption, filled, parsed]
        {
            assert!(has_call_form(valid), "{valid}");
        }
        let (short, other, unnamed) = ("Text::new(caption)", "a::B { ..B::default() }", ".strip_prefix(_).parse()");
        for invalid in
            ["", ".", ".guess(_,_)", ".guess(a)", "a.", "a::", "a::2b", ".()", ".().b", "a.b=", "..a.b", "..a.b =", "a. =", short, other, unnamed]
        {
            assert!(!has_call_form(invalid), "{invalid}");
        }
    }

    /// The number at the end of a command's id is read with `slot_number`, which takes no sign and no leading zero.
    #[test]
    fn a_number_at_the_end_of_an_id_is_read_by_the_shared_function() {
        const FILE: &str = "crates/ui-egui/src/menus/slots.rs";
        const CALL: &str = "id.strip_prefix(_).parse()";
        let found = |path: &str, body: &str| -> Vec<(usize, &str)> {
            let src = format!("fn slot(id: &str) -> Option<usize> {{\n{body}\n}}\n");
            direct_calls(super::ROWS, path, &src, &[]).iter().map(|direct| (direct.line, direct.call)).collect()
        };
        for body in [
            "id.strip_prefix(\"view.goto\")?.parse().ok()",
            "let n: usize = id[\"view.goto\".len()..].parse().unwrap_or(0);",
            "shown() && id[START.len() ..].parse::<usize>().is_ok_and(|n| n > 0)",
            "self.id.strip_prefix(START)?.trim().parse().ok()",
            "id.strip_prefix(START).and_then(|n| n.parse().ok())",
            "if let Some(n) = id.strip_prefix(START) && n.parse::<u8>().is_ok() {}",
        ] {
            assert_eq!(found(FILE, body), [(2, CALL)], "{body}");
            assert_eq!(found("crates/ui-dialogs/src/menus/run.rs", body), [(2, CALL)], "{body}");
            assert_eq!(found("crates/engine/src/cmd/view.rs", body), [(0, ""); 0], "the row is for the interface");
        }
        for (body, lines) in [
            ("let (kind, n) = id.strip_prefix(START)?.split_once('.')?;\nlet kind: u8 = kind.parse().ok()?;\nn.parse().ok()", vec![3, 4]),
            ("if let Some(n) = id.strip_prefix(START) {\n    return n.parse().ok();\n}", vec![3]),
            ("let Some(n) = id.strip_prefix(START) else { return None };\nn.parse().ok()", vec![3]),
        ] {
            assert_eq!(found(FILE, body), lines.into_iter().map(|line| (line, CALL)).collect::<Vec<_>>(), "{body}");
        }
        for body in [
            "slot_number(id.strip_prefix(\"view.goto\")?)",
            "name.strip_prefix(\"Digit\")?.parse().ok()",
            "id.parse().ok()",
            "id[..2].parse().ok()",
            "rid.strip_prefix(START)?.parse().ok()",
            "let n = id.strip_prefix(START)?;\nlet n = text(n);\nn.parse().ok()",
            "let n = id.strip_prefix(START)?;\nrows.iter().find_map(|n| n.parse().ok())",
            "let n = text();\nlet rest = id.strip_prefix(START)?;\nn.parse().ok()",
            "let n = id.strip_prefix(START)?;\nparse(n)",
        ] {
            assert_eq!(found(FILE, body), [(0, ""); 0], "{body}");
        }
    }

    #[test]
    fn a_direct_call_is_found_under_every_name() {
        let cases = [
            "fn f() {\n    craft_doc::layer(1);\n}\n",
            "fn f() {\n    return ::craft_doc::layer(1);\n}\n",
            "fn f(n: u8) {\n    match n { _ => ::craft_doc::layer(n) }\n}\n",
            "fn f()\n    -> ::craft_doc::layer { todo!() }\n",
            "fn f(n: u8) {\n    n > ::craft_doc::layer(1);\n}\n",
            "fn f() {\n    craft_doc /* the crate */ :: layer(1);\n}\n",
            "use craft_doc::layer;\nfn f() {\n    layer(1);\n}\n",
            "use craft_doc::{Limits, layer as one};\nfn f() {\n    one::<u8>(1);\n}\n",
            "use craft_doc as d;\nfn f() {\n    rows.map(d::layer);\n}\n",
            "use craft_doc::*;\nfn f() {\n    layer(1);\n}\n",
            "use craft_doc::*;\nstruct layer { value: u8 }\nfn f() {\n    layer(1);\n}\n",
            "fn f() {\n    use craft_doc::layer;\n    layer(1);\n}\n",
            "use craft_doc::layer as a;\nuse self::a as b;\nfn f() {\n    b(1);\n}\n",
            "use craft_doc::layer;\nmod a {\n    use super::*;\n    fn f() {\n        super::layer(1);\n    }\n}\n",
        ];
        for (src, line) in cases.iter().zip([2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 4, 3, 4, 5]) {
            assert_eq!(lines("crates/engine/src/cmd.rs", src), [line], "{src}");
        }
    }

    #[test]
    fn a_glob_import_in_an_inline_module_is_followed() {
        let through = |items: &str| format!("mod layers {{\n    {items}\n}}\nfn f() {{\n    layers::layer(1);\n}}\n");
        for items in ["pub use craft_doc::*;", "pub use ::craft_doc::*;", "pub use craft_doc::layer;", "use craft_doc as d; pub use d::*;"] {
            assert_eq!(lines("crates/engine/src/cmd.rs", &through(items)), [5], "{items}");
        }
        for items in ["pub use craft_doc::*; pub fn layer(n: u8) {}", "pub use craft_doc::*; pub use other::layer;", "pub use other::*;"] {
            assert_eq!(lines("crates/engine/src/cmd.rs", &through(items)), [0; 0], "{items}");
        }
    }

    /// Without the paths kept, the number of paths grows as a power of the number of modules, and this
    /// file does not finish.
    #[test]
    fn modules_that_import_each_other_with_globs_are_followed_once() {
        const MODULES: usize = 12;
        let modules: String = (0..MODULES)
            .map(|own| {
                let globs: String = (0..MODULES).filter(|other| *other != own).map(|other| format!("    pub use super::m{other}::*;\n")).collect();
                format!("mod m{own} {{\n{globs}}}\n")
            })
            .collect();
        let line = modules.lines().count() + 2;
        let call = format!("{modules}fn f() {{\n    m0::layer(1);\n}}\n");
        assert_eq!(lines("crates/engine/src/cmd.rs", &call), [0; 0]);
        let last = format!("mod m{} {{\n", MODULES - 1);
        let call = call.replace(&last, &format!("{last}pub use craft_doc::layer;\n"));
        assert_eq!(lines("crates/engine/src/cmd.rs", &call), [line + 1]);
    }

    #[test]
    fn a_module_of_the_file_hides_the_crate_of_its_name() {
        let own = "mod craft_doc {\n    pub fn layer(n: u8) {}\n}\n";
        let call = |path: &str| format!("{own}fn f() {{\n    {path}(1);\n}}\n");
        assert_eq!(lines("crates/engine/src/cmd.rs", &call("craft_doc::layer")), [0; 0]);
        assert_eq!(lines("crates/engine/src/cmd.rs", &call("::craft_doc::layer")), [5]);
        let inside = format!("{own}mod a {{\n    fn f() {{\n        craft_doc::layer(1);\n    }}\n}}\n");
        assert_eq!(lines("crates/engine/src/cmd.rs", &inside), [6], "another module does not see it");
        let imported = format!("{own}pub use ::craft_doc::layer;\nfn f() {{\n    self::layer(1);\n}}\n");
        assert_eq!(lines("crates/engine/src/cmd.rs", &imported), [6], "the import names the crate");
    }

    #[test]
    fn a_pattern_that_binds_the_name_is_no_use() {
        let bound = |code: &str| lines("crates/engine/src/cmd.rs", &format!("use craft_doc::layer;\nfn f() {{\n    {code}\n}}\n"));
        assert_eq!(bound("let (layer, count) = (1, 2);\n    show(layer, count);"), [0; 0]);
        assert_eq!(bound("let Some(layer) = one else { return };"), [0; 0]);
        assert_eq!(bound("let (layer, count) = (layer(1), 2);"), [3], "the initializer names the function");
    }

    #[test]
    fn a_path_inside_the_crate_is_followed() {
        let src = "use super::pixels;\nfn f(n: usize) -> bool {\n    n > crate::pixels::MAX || n > pixels::MAX || n > super::pixels::MAX\n}\n";
        assert_eq!(lines("crates/doc/src/read.rs", src), [3, 3, 3]);
        assert_eq!(lines("crates/doc/src/pixels.rs", "const MAX: usize = 1;\nfn f(n: usize) -> bool {\n    n > MAX\n}\n"), [3]);
        assert_eq!(lines("crates/svg/src/read.rs", src), [0; 0], "another crate has a module of that name");
    }

    /// Copied art keeps its connectors attached, and the copies of one path are in `keeps`.
    #[test]
    fn copied_art_goes_through_the_methods_that_keep_connectors() {
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        let copy = "fn stepped(d: &mut Document, n: &Node) -> Node {\n    d.reid(n)\n}\n";
        let copying = [
            "crates/engine/src/cmd/edit.rs",
            "crates/effects/src/placed_image.rs",
            "crates/flatten/src/expand.rs",
            "crates/graph/src/markers.rs",
            "crates/addons/src/lib.rs",
        ];
        for path in copying {
            assert_eq!(told(path, copy), [(2, ".reid(_)")], "{path}");
        }
        assert_eq!(told("crates/doc/src/document_guides.rs", copy), [(0, ""); 0], "the shared methods are in this crate");
        let attached = "fn stepped(d: &mut Document, n: &Node) -> Node {\n    d.reid_with_connectors(n)\n}\n";
        assert_eq!(told("crates/engine/src/cmd/edit.rs", attached), [(0, ""); 0]);
        let dashes = "fn put_dashes(d: &mut Document, n: &Node) -> Node {\n    d.reid(n)\n}\n";
        assert_eq!(told("crates/engine/src/cmd/addons/pathtools.rs", dashes), [(0, ""); 0]);
    }

    /// A file of some objects is written from a copy that leaves out the resources of the others.
    #[test]
    fn a_document_cut_to_other_layers_goes_through_the_shared_method() {
        const FILE: &str = "crates/engine/src/cmd/fileio/export.rs";
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        let own = "fn export_source(doc: &Document) -> Document {\n    let mut d = doc.clone();\n    d.layers = enclosed(doc);\n    d\n}\n";
        assert_eq!(told(FILE, own), [(3, ".layers =")]);
        assert_eq!(told("crates/engine/src/cmd/clipboard.rs", own), [(3, ".layers =")]);
        assert_eq!(told("crates/engine/src/cmd/retype.rs", own), [(0, ""); 0], "the row is for files and the clipboard");
        let measured = "fn alone(doc: &Document) -> Document {\n    let mut d = doc.clone();\n    d.layers = enclosed(doc);\n    d\n}\nfn crop_by(doc: &Document) -> Rect {\n    bounds(&alone(doc))\n}\nfn cut_out(doc: &Document) -> Document {\n    with_single_artboard(alone(doc))\n}\n";
        assert_eq!(told(FILE, measured), [(10, "vectorcraft_engine::cmd::fileio::export::alone")], "a file gets the copy for measuring");
        let crops = "fn all_crops(doc: &Document) -> Document {\n    doc.clone()\n}\nfn cut_out(doc: &Document) -> Document {\n    with_single_artboard(all_crops(doc))\n}\n";
        assert_eq!(told(FILE, crops), [(5, "vectorcraft_engine::cmd::fileio::export::all_crops")]);
        let shared = "fn cut_out(doc: &Document) -> Document {\n    with_single_artboard(cut_to_layers(doc, enclosed(doc)))\n}\n";
        assert_eq!(told(FILE, shared), [(0, ""); 0]);
    }

    /// A picture of art kept under the color settings alone stays when a plug-in is installed.
    #[test]
    fn a_picture_of_art_is_kept_under_the_shared_key() {
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        let panel = "use crate::panels::color_key;\nfn preview_area(app: &App) -> Revision {\n    Revision::of(&(app.shot, color_key()))\n}\n";
        assert_eq!(told("crates/ui-egui/src/panels/flattener_preview.rs", panel), [(3, "vectorcraft_ui_egui::panels::color_key")]);
        let own = "fn node_revision(node: &Arc<Node>) -> Revision {\n    Revision::of(&(address(node), crate::panels::color_key()))\n}\n";
        assert_eq!(told("crates/ui-dialogs/src/panels/layers/thumbs.rs", own), [(2, "vectorcraft_ui_dialogs::panels::color_key")]);
        let state = "impl ThumbSource<Key> for Thumbs {\n    fn revision(&self) -> Revision {\n        Revision::of(&vectorcraft_render::color_settings_key(&self.cms))\n    }\n}\n";
        assert_eq!(told("crates/ui-egui/src/panels/history.rs", state), [(3, "vectorcraft_render::color_settings_key")]);
        let shared = panel.replace("color_key", "picture_key");
        assert_eq!(told("crates/ui-egui/src/panels/flattener_preview.rs", &shared), [(0, ""); 0]);
        let chips = "impl<'a> ColorChips<'a> {\n    fn of(app: &App) -> ColorChips<'a> {\n        ColorChips { color: crate::panels::color_key() }\n    }\n}\n";
        assert_eq!(told("crates/ui-egui/src/toolbar.rs", chips), [(0, ""); 0], "chips show no art");
        assert_eq!(told("crates/ui-egui/src/dock.rs", chips), [(3, "vectorcraft_ui_egui::panels::color_key")], "the entry is for one file");
        let raster = "fn color_key() -> u64 {\n    1\n}\nfn key() -> Key {\n    Key { color: color_key() }\n}\n";
        assert_eq!(told("crates/ui-egui/src/canvas/raster.rs", raster), [(0, ""); 0], "another function of that name");
    }

    /// A preview with the default options shows pure black in the color of its ink.
    #[test]
    fn a_preview_is_drawn_with_the_options_of_a_preview() {
        const PANEL: &str = "crates/ui-egui/src/panels/navigator.rs";
        const FILLED: &str = "vectorcraft_render::RenderOptions { ..Default::default() }";
        const DEFAULT: &str = "vectorcraft_render::RenderOptions::default";
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        let options =
            "fn options() -> vectorcraft_render::RenderOptions {\n    vectorcraft_render::RenderOptions { trim: true, ..Default::default() }\n}\n";
        for (src, call) in [
            (options, FILLED),
            (
                "use vectorcraft_render::RenderOptions as Look;\nfn draw(doc: &Document) -> Image { paint(doc, &Look {\n    trim: true,\n    ..Default::default()\n}) }\n",
                FILLED,
            ),
            (
                "use vectorcraft_render::RenderOptions;\nfn options() -> RenderOptions { RenderOptions { trim: true, ..RenderOptions::default() } }\n",
                DEFAULT,
            ),
            (
                "fn draw(doc: &Document) -> Image {\n    RENDERER.with(|r| r.borrow_mut().render_region_words(doc, PAGE, 1.0, true))\n}\n",
                ".render_region_words()",
            ),
            (
                "fn draw(r: &mut Renderer, doc: &Document) -> Image {\n    r.render_node_thumbnail(doc, &doc.art, 32, None)\n}\n",
                ".render_node_thumbnail()",
            ),
        ] {
            assert_eq!(told(PANEL, src), [(2, call)], "{src}");
        }
        for path in ["std::default::", "::std::default::", "core::default::", "::core::default::"] {
            let qualified = options.replace("..Default::default()", &format!("..{path}Default::default()"));
            assert_eq!(told(PANEL, &qualified), [(2, FILLED)], "{qualified}");
        }
        for src in [
            "fn options() -> vectorcraft_render::RenderOptions {\n    vectorcraft_render::RenderOptions { trim: true, ..vectorcraft_render::RenderOptions::for_preview() }\n}\n",
            "use vectorcraft_render::RenderOptions;\nfn options(frame: &RenderOptions) -> RenderOptions {\n    RenderOptions { trim: true, ..frame.clone() }\n}\n",
            // The literal inside takes the defaults of its own type.
            "use vectorcraft_render::RenderOptions;\nfn options() -> RenderOptions {\n    RenderOptions { proof: Some(Setup { paper: true, ..Default::default() }), ..RenderOptions::for_preview() }\n}\n",
            "fn draw(r: &mut Renderer, doc: &Document) -> Image {\n    r.render_region_with_words(doc, PAGE, 1.0, &options())\n}\n",
        ] {
            assert_eq!(told(PANEL, src), [(0, ""); 0], "{src}");
        }
        assert_eq!(told("crates/engine/src/cmd/fileio/eps.rs", options), [(0, ""); 0], "an export has options of its own");
    }

    /// An encoder without a base looks for a linked file by its own path only, and not beside the document.
    #[test]
    fn an_encoder_without_the_place_of_the_document_is_reported() {
        const FILE: &str = "crates/engine/src/cmd/fileio/export.rs";
        const DIALOG: &str = "crates/ui-egui/src/dialogs/save.rs";
        const OF_FILEIO: &str = "vectorcraft_engine::cmd::fileio::encode_all";
        const BASE: &str = "vectorcraft_engine::cmd::links::LinkBase::default";
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        for (path, src, call) in [
            (FILE, "fn export(doc: &Document) {\n    super::encode_all(doc, ID, P);\n}\n", OF_FILEIO),
            (DIALOG, "fn export(doc: &Document) {\n    vectorcraft_engine::cmd::fileio::encode_all(doc, ID, P);\n}\n", OF_FILEIO),
            (DIALOG, "use vectorcraft_engine::cmd::fileio;\nfn export(doc: &Document) { fileio::encode_all(doc, ID, P); }\n", OF_FILEIO),
            (FILE, "fn export(doc: &Document) {\n    super::pdf::encode(C, doc, P);\n}\n", "vectorcraft_engine::cmd::fileio::pdf::encode"),
            (FILE, "use super::super::links::LinkBase;\nfn export(doc: &Document) { with_base(doc, LinkBase::default()); }\n", BASE),
        ] {
            assert_eq!(told(path, src), [(2, call)], "{src}");
        }
        let with_base =
            "use super::super::links::LinkBase;\nfn export(st: &DocState) {\n    super::encode_all_with_base(&st.doc, ID, P, LinkBase::of(st));\n}\n";
        let own = "fn encode(doc: &Document) {}\nfn export(doc: &Document) {\n    encode(doc);\n    super::encode::anti_alias(P);\n    super::dxf::encode(doc);\n}\n";
        let kept =
            "use super::super::links::LinkBase;\nfn encode_all(doc: &Document) {\n    encode_all_with_base(doc, ID, P, LinkBase::default());\n}\n";
        assert_eq!(told(FILE, with_base), [(0, ""); 0]);
        assert_eq!(told(FILE, own), [(0, ""); 0], "the encoders of single formats take no base or need one");
        assert_eq!(told("crates/engine/src/cmd/fileio/encode.rs", kept), [(0, ""); 0]);
        assert_eq!(told(FILE, kept), [(3, BASE)], "only the encoder of that name in its own file is kept");
    }

    /// `area` gives 0 for a path it cannot measure, so shipped code measures with `try_area`.
    #[test]
    fn an_area_that_hides_a_failure_is_reported() {
        const FILE: &str = "crates/engine/src/cmd/cut.rs";
        const DIRECT: &str = "craft_pathops::area";
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().map(|direct| (direct.line, direct.call)).collect()
        };
        for (path, import, code, call) in [
            (FILE, "use craft_geom::FillRule;", "craft_pathops::area(p, RULE) > 0.0", DIRECT),
            (FILE, "use craft_pathops as po;", "po::area(p, RULE) > 0.0", DIRECT),
            (FILE, "use craft_pathops::{self as po, BoolOp};", "po::area(p, RULE) > 0.0", DIRECT),
            (FILE, "use craft_pathops::{BoolOp, area};", "area(p, RULE) > 0.0", DIRECT),
            (
                "crates/engine/src/cmd/buildcmds/live_paint.rs",
                "use super::{b, po};",
                "po::area(p, RULE) > 0.0",
                "vectorcraft_engine::cmd::buildcmds::po::area",
            ),
            ("crates/tools/src/builder/map.rs", "use super::*;", "po::area(p, RULE) > 0.0", "vectorcraft_tools::builder::po::area"),
            ("crates/flatten/src/apply.rs", "use super::{Paint, po};", "po::area(p, RULE) > 0.0", "vectorcraft_flatten::po::area"),
        ] {
            let src = format!("{import}\nfn shows(p: &PathData) -> bool {{\n    {code}\n}}\n");
            assert_eq!(told(path, &src), [(3, call)], "{src}");
        }
        let measured = "use craft_pathops as po;\nfn shows(p: &PathData) -> bool {\n    po::try_area(p, RULE).map_or(true, |area| area > 0.0)\n}\n";
        assert_eq!(told(FILE, measured), [(0, ""); 0]);
        let test =
            "use craft_pathops as po;\n#[cfg(test)]\nmod tests {\n    fn filled(p: &PathData) -> f64 {\n        super::po::area(p, RULE)\n    }\n}\n";
        assert_eq!(told(FILE, test), [(0, ""); 0], "a test that measures its own paths may use it");
    }

    /// `trap_band` gives no strip for shapes it cannot combine, so shipped code makes strips with `try_trap_band`.
    #[test]
    fn a_trap_strip_that_hides_a_failure_is_reported() {
        const FILE: &str = "crates/effects/src/trap.rs";
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().map(|direct| (direct.line, direct.call)).collect()
        };
        let strip = |import: &str, call: &str| format!("{import}\nfn strip(a: &PathData, b: &PathData) -> PathData {{\n    {call}(a, b)\n}}\n");
        for (path, import, call, hit) in [
            (FILE, "use craft_pathops as po;", "po::trap_band", "craft_pathops::trap_band"),
            (FILE, "use craft_pathops::trap_band;", "trap_band", "craft_pathops::trap_band"),
            ("crates/effects/src/group/clipped.rs", "use super::*;", "po::trap_band", "vectorcraft_effects::group::po::trap_band"),
            ("crates/engine/src/cmd/pathops/trap.rs", "use super::po;", "po::trap_band", "vectorcraft_engine::cmd::pathops::po::trap_band"),
        ] {
            let src = strip(import, call);
            assert_eq!(told(path, &src), [(3, hit)], "{src}");
        }
        assert_eq!(told(FILE, &strip("use craft_pathops as po;", "po::try_trap_band")), [(0, ""); 0]);
    }

    #[test]
    fn an_assignment_to_the_field_is_found() {
        let src = "fn f(app: &mut App) {\n    app.ui.status = a();\n    app.ui\n        .status = b();\n    app.ui.status += c();\n    (app.ui.status) = d();\n    (app.ui).status = text;\n    ui.status = None;\n    f(app.ui).status = 1;\n    app.ui().status = 1;\n}\n";
        assert_eq!(lines("crates/ui-egui/src/a.rs", src), [2, 4, 5, 6, 7]);
        let owned = "fn f(r: Reader) {\n    r.limit = 1;\n    self.r.limit <<= 1;\n    r.limit < 1;\n}\n";
        assert_eq!(lines("crates/doc/src/a.rs", owned), [2, 3], "a call without a dot at the start takes a local too");
        let reads = "fn f(app: &App) -> bool {\n    let status = &app.ui.status;\n    app.job.status = 1;\n    app.gui.status = 1;\n    // app.ui.status = 1;\n    app.ui.status == \"ui.status = \" || app.ui.status <= a\n}\n";
        assert_eq!(lines("crates/ui-egui/src/a.rs", reads), [0; 0]);
        assert_eq!(lines("crates/ui-dialogs/src/a.rs", src), [0; 0], "the row is for another crate");
    }

    #[test]
    fn a_use_of_the_field_is_found() {
        let src = "fn f(app: &mut App, host: &mut Host) {\n    app.host.show.as_mut().ok_or(e)?(path)?;\n    if let Some(show) = &mut host\n        .show {}\n    (app.host.show)(path);\n    let on = app.host.show.is_some();\n    app.host.show = None;\n}\n";
        assert_eq!(lines("crates/doc/src/a.rs", src), [2, 4, 5, 6, 7]);
        let other = "struct Host { show: u8 }\nfn f(app: &App, show: u8) {\n    app.show;\n    app.ghost.show;\n    app.host.show(path);\n    app.host.shows;\n    Host { show };\n    // app.host.show\n}\n";
        assert_eq!(lines("crates/doc/src/a.rs", other), [0; 0]);
        assert_eq!(lines("crates/svg/src/a.rs", src), [0; 0], "the row is for another crate");
    }

    /// `&mut` of the field counts, and an assignment to it does not.
    #[test]
    fn a_read_of_the_page_knockout_goes_through_the_shared_method() {
        const READ: &str = ".page_knockout";
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        let file = "crates/engine/src/cmd/fileio/outlines.rs";
        let reads = "fn document(doc: &mut Document) {\n    let used = Use { knocks_out: doc.page_knockout };\n    let was = std::mem::take(&mut self.doc\n        .page_knockout);\n    if src.page_knockout == was {}\n    *slot(doc.page_knockout) = 2;\n    let (a, b) = (doc.page_knockout, 1);\n}\n";
        assert_eq!(told(file, reads), [(2, READ), (4, READ), (5, READ), (6, READ), (7, READ)]);
        let calls = "fn f(doc: &mut Document) {\n    *slot::<bool>(doc.page_knockout) = false;\n    *slot::<Vec<u8>>(doc.page_knockout) |= 1;\n    let on = (doc.page_knockout) == was;\n    let on = (doc.page_knockout) <= was;\n}\n";
        assert_eq!(told(file, calls), [(2, READ), (3, READ), (4, READ), (5, READ)]);
        let grouped = "fn f(d: &mut Document) {\n    (d.page_knockout) = true;\n    (d.page_knockout) |= true;\n    ((d.page_knockout)) &= on;\n    d.page_knockout |= true;\n}\n";
        assert_eq!(told(file, grouped), [(0, ""); 0]);
        let others = "fn f(doc: &mut Document, page_knockout: bool) {\n    doc.page_knockout = page_knockout;\n    (doc.page_isolate, doc.page_knockout) = (false, false);\n    (doc.page_knockout, [doc.page_isolate, on]) = flags;\n    [doc.page_knockout, on] = flags;\n    let on = doc.in_knockout_page(id);\n    doc.page_knockout();\n    Self { page_knockout, on }\n}\n";
        assert_eq!(told(file, others), [(0, ""); 0]);
        let kept = "impl TypeOutliner {\n    fn objects(&mut self, doc: &mut Document) {\n        let was = std::mem::take(&mut doc.page_knockout);\n    }\n    fn document(&mut self, doc: &Document) {\n        self.masks(doc.page_knockout);\n    }\n}\n";
        assert_eq!(told(file, kept), [(6, READ)]);
        let tested = "#[cfg(test)]\nmod tests {\n    fn f(doc: &Document) {\n        assert!(doc.page_knockout);\n    }\n}\n";
        assert_eq!(told(file, tested), [(0, ""); 0]);
    }

    #[test]
    fn a_file_reaches_another_app_only_through_the_checked_functions() {
        let found = |path: &str, src: &str| {
            let hits = direct_calls(super::ROWS, path, src, &[]);
            hits.iter().map(|hit| hit.call).collect::<Vec<_>>()
        };
        let panel = "crates/ui-egui/src/panels/links.rs";
        let direct = "fn open_file(app: &mut App, info: &Value) -> Result<(), String> {\n    let path = text(info);\n    app.services.reveal.as_mut().ok_or(NONE)?(path)?;\n    app.services.open_file.as_mut().ok_or(NONE)?(path)\n}\n";
        assert_eq!(found(panel, direct), ["services.reveal", "services.open_file"]);
        let browser = "fn f(app: &mut App) {\n    if let Some(open) = app.services.open_file_url.as_mut() {\n        open(url);\n    }\n}\n";
        assert_eq!(found(panel, browser), ["services.open_file_url"]);
        assert_eq!(found(panel, "fn f(app: &mut App) {\n    crate::io::reveal_path(app, ID, path);\n}\n"), [""; 0]);
        let started =
            "use craft::platform::open;\nuse std::process::Command;\nfn f() {\n    open::open_with(app, path);\n    Command::new(app);\n}\n";
        assert_eq!(found(panel, started), ["craft::platform::open::open_with", "std::process::Command::new"]);
        let viewed = "use crate::io;\nfn f(app: &mut App) {\n    app.open_url(&io::file_url(path));\n}\n";
        assert_eq!(found(panel, viewed), ["vectorcraft_ui_egui::io::file_url"]);
        assert_eq!(found("crates/ui-dialogs/src/a.rs", viewed), ["vectorcraft_ui_dialogs::io::file_url"]);
        let imported = "use vectorcraft_ui_dialogs::io::export::file_url;\nfn f(app: &mut App) {\n    app.open_url(&file_url(path));\n}\n";
        assert_eq!(found(panel, imported), ["vectorcraft_ui_dialogs::io::export::file_url"]);
    }

    #[test]
    fn a_region_with_an_overlap_in_a_group_is_asked_for_by_the_shared_method() {
        let told = |path: &str, src: &str| -> Vec<(usize, &str)> {
            let found = direct_calls(super::ROWS, path, src, &[]);
            found.iter().filter(|direct| !direct.is_kept(super::ROWS)).map(|direct| (direct.line, direct.call)).collect()
        };
        let own = "fn measured(clip: &Node) -> bool {\n    clip.extras().clip_intersect\n        || clip\n            .extras()\n            .clip_intersect\n        || clip.clips_by_overlap()\n}\n";
        let hits = [(2, ".extras().clip_intersect"), (5, ".extras().clip_intersect"), (6, ".clips_by_overlap()")];
        assert_eq!(told("crates/doc/src/pattern.rs", own), hits);
        let kept = "impl Node {\n    pub fn clip_box(&self) -> bool {\n        self.clips_by_overlap()\n    }\n}\n";
        assert_eq!(told("crates/doc/src/node/ops.rs", kept), [(0, ""); 0]);
        assert_eq!(told("crates/doc/src/pattern.rs", kept), [(3, ".clips_by_overlap()")]);
        let other = "fn mark(n: &mut Node) -> bool {\n    n.extras_mut().clip_intersect = true;\n    n.extras().clip_pieces || n.extras.clip_intersect || n.holds_clip_overlap() || (n.extras)().clip_intersect\n}\n";
        assert_eq!(told("crates/doc/src/pattern.rs", other), [(0, ""); 0]);
        let test = "#[cfg(test)]\nmod tests {\n    fn f(n: &Node) -> bool {\n        n.extras().clip_intersect\n    }\n}\n";
        assert_eq!(told("crates/doc/src/pattern.rs", test), [(0, ""); 0], "a test can read the mark");
    }

    #[test]
    fn a_method_is_found_by_its_name() {
        let src = "fn guess() {}\nfn f(r: Reader) {\n    r.guess()?;\n    r\n        .guess::<u8>();\n    guess();\n    r.guess;\n}\n";
        assert_eq!(lines("crates/doc/src/a.rs", src), [3, 5]);
    }

    #[test]
    fn a_layout_made_by_hand_is_found() {
        let src = "use craft::ui::layout_components::Grid;\nfn form(ui: &mut Ui) {\n    egui::Grid::new(\"a\").show(ui, rows);\n    ui.columns(2, |cells| rows(cells));\n    Table::new(\"b\").columns(wide).show(ui);\n    Grid::new(&WIDTHS).show(ui, rows);\n    Text::new(name).show(ui);\n    TextField::new(name, bind).show(ui);\n    egui::Ui::columns(ui, 2, draw); egui::Ui::columns_const(ui, draw);\n    ui.columns_const(draw);\n}\n";
        let found = |src: &str| direct_calls(LAYOUT, "crates/ui-egui/src/form.rs", src, &[]).iter().map(|direct| direct.line).collect::<Vec<_>>();
        assert_eq!(found(src), [7, 3, 4, 10, 9, 9]);
        let imported = src.replace("craft::ui::layout_components::Grid", "egui::Grid");
        assert_eq!(found(&imported), [7, 3, 6, 4, 10, 9, 9]);
    }

    #[test]
    fn the_older_places_of_a_function_can_only_get_fewer() {
        let told = |captions: usize| {
            let src = format!(
                "fn form(ui: &mut Ui) {{\n{}}}\n",
                "    Text::new(name).show(ui);\n    TextField::new(name, bind).show(ui);\n".repeat(captions)
            );
            problems(LAYOUT, &direct_calls(LAYOUT, "crates/ui-egui/src/form.rs", &src, &[]))
        };
        assert_eq!(told(2), [""; 0]);
        let more = told(3);
        assert_eq!(more.len(), 4, "each place and how to keep one: {more:?}");
        assert_eq!(
            more[1],
            "crates/ui-egui/src/form.rs:4: [shared-method] in `form`: `Text::new(caption) before its control` (3 in this function, 2 of them older than the rule): use `Field`: it lines up"
        );
        let fewer = told(1);
        assert_eq!(fewer.len(), 1, "{fewer:?}");
        assert!(fewer[0].contains("has 1 of the 2 older places") && fewer[0].ends_with("lower its number to 1"), "{fewer:?}");
        let fewer = told(0);
        assert_eq!(fewer.len(), 1, "{fewer:?}");
        assert!(
            fewer[0].contains("`form` of crates/ui-egui/src/form.rs has 0 of the 2 older places") && fewer[0].ends_with("remove its entry"),
            "{fewer:?}"
        );
        let method =
            "impl Panel {\n    fn form(ui: &mut Ui) {\n        Text::new(name).show(ui);\n        TextField::new(name, bind).show(ui);\n    }\n}\n";
        let found = |src: &str| direct_calls(LAYOUT, "crates/ui-egui/src/form.rs", src, &[]);
        let moved = problems(LAYOUT, &found(method));
        assert_eq!(moved.len(), 3, "a function of a type is another function: {moved:?}");
        assert!(moved[0].contains("in `Panel::form`"), "{moved:?}");
        assert_eq!(found(&format!("mod cpu {{\n{method}}}\n"))[0].function, "cpu::Panel::form");
        let functions = |head: &str| found(&method.replacen("impl Panel", head, 1)).into_iter().map(|direct| direct.function).collect::<Vec<_>>();
        assert_eq!(functions("impl a::Panel"), ["a::Panel::form"]);
        assert_eq!(functions("impl a :: Panel"), ["a::Panel::form"]);
        assert_eq!(functions("impl<T> Show for b::Panel<T> where T: Copy"), ["b::Panel::form"], "another type of that name");
    }

    #[test]
    fn an_item_of_the_file_hides_a_name_of_a_glob_import() {
        let found = |src: &str| direct_calls(LAYOUT, "crates/ui-egui/src/form.rs", src, &[]).iter().map(|direct| direct.line).collect::<Vec<_>>();
        let own = "struct Grid;\nimpl Grid {\n    fn new() -> Self { Self }\n}\n";
        assert_eq!(found(&format!("use egui::*;\n{own}fn f() {{\n    Grid::new();\n    egui::Grid::new(1);\n}}\n")), [8]);
        assert_eq!(found("mod a {\n    pub use egui::*;\n    pub enum Grid {}\n}\nfn f() {\n    a::Grid::new();\n}\n"), [0; 0]);
        for import in ["use egui::*;", "use egui::Grid;"] {
            let src = format!("{import}\nfn f() {{\n    struct Grid;\n    Grid::new();\n}}\nfn g() {{\n    Grid::new(1);\n}}\n");
            assert_eq!(found(&src), [7], "{import}");
        }
        let nearer = "struct Grid;\nfn f() {\n    use egui::*;\n    Grid::new(1);\n}\n";
        assert_eq!(found(nearer), [4], "the import is in a block inside of the module with the type");
        let innermost = "use egui::Grid;\nfn f() {\n    struct Grid;\n    {\n        use egui::*;\n        Grid::new(1);\n    }\n}\n";
        assert_eq!(found(innermost), [6], "the import is in a block inside of the one with the type");
        let module = "fn f() {\n    mod layout {\n        pub use egui::Grid;\n    }\n    layout::Grid::new(1);\n}\n";
        assert_eq!(found(module), [5], "a module in a block");
        let associated = "use egui::*;\nimpl Show for Row {\n    type Grid = u8;\n    fn f() {\n        Grid::new(1);\n    }\n}\n";
        assert_eq!(found(associated), [5], "the type of the `impl` is `Self::Grid`");
        let value = "use craft_doc::*;\nfn f() {\n    fn layer(n: u8) {}\n    layer(1);\n}\nfn g() {\n    layer(1);\n}\n";
        assert_eq!(lines("crates/engine/src/cmd.rs", value), [7], "a function in a block");
        let parameter = "use craft_doc::*;\nfn rows<const N: u8, const layer: u8>() {}\nfn f() {\n    layer(1);\n}\n";
        assert_eq!(lines("crates/engine/src/cmd.rs", parameter), [4], "a generic parameter of another function");
    }

    #[test]
    fn a_generic_parameter_hides_an_imported_name() {
        let found = |src: &str| direct_calls(LAYOUT, "crates/ui-egui/src/form.rs", src, &[]).iter().map(|direct| direct.line).collect::<Vec<_>>();
        for import in ["use egui::*;", "use egui::Grid;"] {
            for own in [
                "fn form<Grid: Factory>() {\nGrid::new();\n}",
                "fn form<'a, const N: usize, Grid: Factory<'a>>() {\nGrid::new();\n}",
                "fn form<#[expect(unused)] Grid>() where Grid: Factory {\nGrid::new();\n}",
                "impl<Grid: Factory> Form<Grid> {\nfn show() {\nif on {\nGrid::new();\n}\n}\n}",
                "trait Form<Grid: Factory> {\nfn show() {\nGrid::new();\n}\n}",
            ] {
                assert_eq!(found(&format!("{import}\n{own}\n")), [0; 0], "{import} {own}");
            }
            let others = "fn rows<Grid: Factory>() {}\nimpl<Grid> Form<Grid> {}\nfn form(rows: Vec<Grid>) {\nGrid::new(1);\n}\n";
            assert_eq!(found(&format!("{import}\n{others}")), [5], "{import} the parameters of other items");
            let nearer = format!("fn form<Grid: Factory>() {{\n{import}\nGrid::new(1);\n}}\n");
            assert_eq!(found(&nearer), [3], "{import} in the body comes before the parameter");
        }
        for import in ["use craft_doc::*;", "use craft_doc::layer;"] {
            let constant = |list: &str| lines("crates/engine/src/cmd.rs", &format!("{import}\nfn f<{list}>() -> u8 {{\nlayer\n}}\n"));
            assert_eq!(constant("T, const layer: u8"), [0; 0], "{import}");
            assert_eq!(constant("T, const N: u8"), [3], "{import}");
        }
    }

    #[test]
    fn a_nearer_glob_import_comes_before_the_imports_around_it() {
        let rows = [Row { instead: "`craft::ui::layout_components::Grid`, which lines up", ..LAYOUT[0] }];
        let found = |outer: &str, inner: &str| {
            let src = format!("{outer}\nfn form(ui: &mut Ui) {{\n{inner}\nGrid::new(1).show(ui, rows);\n}}\n");
            direct_calls(&rows, "crates/ui-egui/src/form.rs", &src, &[]).iter().map(|direct| direct.line).collect::<Vec<_>>()
        };
        let shared = "use craft::ui::layout_components::*;";
        assert_eq!(found("use egui::Grid;", shared), [0; 0]);
        assert_eq!(found("use egui::*;", shared), [0; 0]);
        assert_eq!(found("use craft::ui::layout_components::Grid;", "use egui::*;"), [4]);
        assert_eq!(found(shared, "use egui::*;"), [4]);
        assert_eq!(found("", &format!("use egui::Grid; {shared}")), [4], "a named import comes before a `*` of its own block");
        assert_eq!(found("use craft::ui::layout_components::Grid;\nuse egui::*;", ""), [0; 0], "also in the module");
        assert_eq!(found("use craft::ui::layout_components::*;\nuse egui::Grid;", ""), [5], "also in the module");
        assert_eq!(found("use egui::Grid;", "use std::fmt::*;"), [4], "a module that is not known to have the name");
        assert_eq!(found("use egui::Grid;", "use self::*;"), [4], "the module has the import");
        assert_eq!(found("use egui::*;", "struct Grid; use std::fmt::*;"), [0; 0], "the item of the block");
    }

    #[test]
    fn other_names_are_not_found() {
        let cases = [
            "fn layer(n: u8) {}\nfn f() {\n    layer(1);\n}\n",
            "use craft_doc::*;\nfn layer(n: u8) {}\nfn f() {\n    layer(1);\n}\n",
            "use craft_doc::*;\nconst layer: u8 = 1;\nfn f() {\n    show(layer);\n}\n",
            "use craft_doc::*;\nstatic layer: u8 = 1;\nfn f() {\n    show(layer);\n}\n",
            "use craft_doc::*;\nstatic mut layer: u8 = 1;\nfn f() {\n    show(layer);\n}\n",
            "use craft_doc::*;\nstruct layer(u8);\nfn f() {\n    layer(1);\n}\n",
            "use craft_doc::layer;\nfn f() {\n    let layer = 1;\n    show(layer);\n}\n",
            "use craft_doc::layer;\nfn f(a: &A) {\n    a.layer(1);\n    a.layer;\n    layer!(1);\n    A { layer: 1 };\n    other::layer(1);\n}\n",
            "use craft_doc::layer;\nfn f(layer: fn(u8)) {\n    layer(1);\n}\n",
            "use craft_doc::layer;\nfn f() {\n    use other::layer;\n    layer(1);\n}\n",
            "#[cfg(windows)]\nuse craft_doc::layer as one;\n#[cfg(not(windows))]\nuse other::one;\n#[cfg(unix)]\nfn f() {\n    one(1);\n}\n",
            "fn f() {\n    <craft_doc>::layer(1);\n}\n",
            "fn f() {\n    <T as Trait<A>>::craft_doc::layer(1);\n}\n",
            "// craft_doc::layer(1)\nfn f() -> &'static str {\n    \"craft_doc::layer(1)\"\n}\n",
            "mod a {\n    use craft_doc::layer;\n}\nfn f() {\n    layer(1);\n}\n",
        ];
        for src in cases {
            assert_eq!(lines("crates/engine/src/cmd.rs", src), [0; 0], "{src}");
        }
    }

    #[test]
    fn a_cfg_on_the_module_of_the_file_counts() {
        let src = "#[cfg(windows)]\nuse craft_doc::layer as one;\n#[cfg(unix)]\nuse other::one;\nfn f(r: Reader) {\n    one(1);\n    r.guess();\n}\n";
        let found =
            |pred: &str| direct_calls(ROWS, "crates/doc/src/a.rs", src, &[pred.to_owned()]).iter().map(|direct| direct.line).collect::<Vec<_>>();
        assert_eq!(found("windows"), [6, 7]);
        assert_eq!(found("unix"), [7]);
        assert_eq!(found("test"), [7], "only the row for tests too");

        let src = "fn f(mut r: Reader) {\n    r.guess();\n    #[cfg(windows)]\n    r.guess();\n    #[cfg(windows)]\n    r.limit = 1;\n}\n";
        let rows = [Row { tests: false, ..ROWS[2] }];
        let found =
            |pred: &str| direct_calls(&rows, "crates/doc/src/a.rs", src, &[pred.to_owned()]).iter().map(|direct| direct.line).collect::<Vec<_>>();
        assert_eq!(found("windows"), [2, 4, 6]);
        assert_eq!(found("unix"), [2]);
    }

    #[test]
    fn test_code_counts_only_when_the_row_says_so() {
        let src = "#[cfg(test)]\nmod tests {\n    fn f(r: Reader) {\n        craft_doc::layer(1);\n        r.guess();\n    }\n}\n";
        assert_eq!(lines("crates/doc/src/a.rs", src), [5]);
        assert_eq!(lines("crates/doc/src/tests.rs", "fn f(r: Reader) {\n    craft_doc::layer(1);\n    r.guess();\n}\n"), [3]);
        let src = "fn f(app: &mut App) {\n    #[cfg(any(test, feature = \"testing\"))]\n    app.ui.status = a();\n    app.ui.status = b();\n}\n";
        assert_eq!(lines("crates/ui-egui/src/a.rs", src), [4]);
    }

    #[test]
    fn a_kept_call_becomes_unused_when_its_module_moves_to_tests() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        git(root, &["init", "--quiet"]).unwrap();
        let parent = "crates/ui-egui/src/lib.rs";
        let kept = ROWS[0].keeps[0].file;
        std::fs::create_dir_all(root.join("crates/ui-egui/src")).unwrap();
        std::fs::write(root.join(parent), "mod app;\n").unwrap();
        std::fs::write(root.join(kept), "impl App {\n    fn status(&mut self, s: String) {\n        self.ui.status = s;\n    }\n}\n").unwrap();
        let files = [parent.to_owned(), kept.to_owned()];
        let check = || check_rows(root, &files, ROWS);
        assert_eq!(check(), Ok(()));

        std::fs::write(root.join(parent), "#[cfg(test)]\nmod app;\n").unwrap();
        let failed = check().unwrap_err();
        assert!(failed.contains(&format!("`App::status` of {kept} no longer has `.ui.status =`")), "{failed}");
    }

    const SHARED_HIT: &str = "crates/x/src/lib.rs:2: [shared-method] in `read_layer`: `craft_doc::pcraft_layer_rgba`";
    const TEST_FILE: &str = "crates/x/tests/waits.rs";

    fn run_with_shared_hit(add_sleep: bool) -> String {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(".cargo/config.toml", "[env]\nPROPTEST_RNG_SEED = \"7\"\n");
        write(TABLE, "");
        write("crates/x/src/lib.rs", "fn read_layer() {\n    craft_doc::pcraft_layer_rgba(1);\n}\n");
        write(TEST_FILE, "#[test]\nfn waits() {\n    assert_eq!(read(), 1);\n}\n");
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "."]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        let base = git(root, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit-tree", &tree, "-m", "base"]).unwrap();
        if add_sleep {
            write(TEST_FILE, "#[test]\nfn waits() {\n    std::thread::sleep(WAIT);\n    assert_eq!(read(), 1);\n}\n");
        } else {
            assert_eq!(run(root, &["--all"]), Ok(()));
        }
        run(root, &["--base", &base]).unwrap_err()
    }

    #[test]
    fn run_reports_a_shared_method_hit_in_an_unchanged_file() {
        let failed = run_with_shared_hit(false);
        assert!(failed.contains(SHARED_HIT), "{failed}");
    }

    #[test]
    fn run_reports_both_a_shared_method_hit_and_a_changed_line_hit() {
        let failed = run_with_shared_hit(true);
        assert!(failed.contains(SHARED_HIT) && failed.contains(&format!("{TEST_FILE}:3: [sleep]")), "{failed}");
    }

    #[test]
    fn the_rows_apply_only_to_the_repository_with_the_table() {
        let root = crate::root();
        assert!(root.join(TABLE).is_file(), "the check does nothing when {TABLE} is another file");
        assert_eq!(check(&root, &[]), Ok(()));
        let found = check(&root, &[TABLE.to_owned()]);
        assert!(found.is_err_and(|told| told.contains("no longer has")), "the kept functions are not among the files");
    }

    #[test]
    fn the_message_names_the_method_and_an_unused_entry_is_reported() {
        let kept = "impl App {\n    fn status(&mut self, s: String) {\n        self.ui.status = s;\n    }\n    fn f(&mut self) {\n        self.ui.status = a();\n    }\n}\n";
        let found = direct_calls(ROWS, "crates/ui-egui/src/app.rs", kept, &[]);
        let hit =
            |line, function: &str| Direct { row: 0, call: ".ui.status =", path: "crates/ui-egui/src/app.rs".into(), line, function: function.into() };
        assert_eq!(found, [hit(3, "App::status"), hit(6, "App::f")]);
        let told = problems(ROWS, &found);
        assert_eq!(told.len(), 2, "the hit and how to keep one: {told:?}");
        assert_eq!(told[0], "crates/ui-egui/src/app.rs:6: [shared-method] in `App::f`: `.ui.status =`: use `status(text)`: it counts the message");
        assert_eq!(problems(ROWS, &found[..1]), [""; 0]);
        let unused = problems(ROWS, &[]);
        assert_eq!(unused.len(), 1, "{unused:?}");
        assert!(unused[0].contains("`App::status` of crates/ui-egui/src/app.rs no longer has `.ui.status =`"), "{unused:?}");
    }
}
