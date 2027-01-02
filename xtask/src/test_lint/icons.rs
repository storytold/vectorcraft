//! The `icons` step: every button that shows a command has an icon, read from the text of the sources.
//!
//! - A command that a toolbar made with New Toolbar can hold, which is a Command Palette result or an item
//!   of the menu bar, has a row in `ICONS` of [`ICONS_RS`], or belongs to a numbered family up to its last
//!   number, the Align commands, the Pathfinder commands or the tools, which show the icons of their panels.
//!   A button that shows text on purpose is listed in [`TEXT`].
//! - A panel of the Window menu is in `ICON_PANELS` or is a dock tab, which give its icon.
//! - A `Button`, `ToggleButton` or `Segmented` entry in the Control bar, the bars at the selection and the
//!   Properties panel gets its `.icon(…)`, or is one of [`WORD_BUTTONS`]. A default Quick Action has an icon as a toolbar's
//!   button, or in `action_icon` of [`QUICK_ACTIONS`].
//! - Each icon that these name is a drawing of the app or of the framework, and no two commands name the
//!   same one. Each command has at most one row in `ICONS`. Each drawing in `COMMAND_DRAWINGS` is named
//!   by `ICONS` or `SLOT_ICONS` and differs from the others. Drawings for other buttons belong in `icon_data.rs`.
//! - The ink of each drawing in [`DRAWINGS`] stays inside its box of 24 units and is at least 20 units long on its
//!   longer side, or the drawing is listed in `SMALL` of `icons/ink.rs`.
//!
//! The source scan can miss menu rows with computed command IDs and effects with IDs it cannot read.
//! It does not check framework icon names held in variables.
//! The test `a_button_without_an_icon_is_listed_as_text` in `custom_toolbars/items/tests.rs` checks
//! palette results, including every built-in effect in the Effect menu, and menu buttons against [`TEXT`].

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde_json::Value;

use super::catalog_rows::Source;
use super::command_specs;
use super::flow::{self, Span, arguments, unborrowed};
use super::{
    Lines, calls_at, contains, impl_self_type, in_regions, is_assignment, is_ident, is_test_file, literals_in, macro_args, matching, parallel,
    read_all, skip_turbofish, skip_ws, split_args, statement_end, test_regions, tests_in, words,
};

mod ink;

/// The interface's own reader of a params doc.
#[path = "../../../crates/ui-egui/src/shortcut_editor/params_doc.rs"]
mod params_doc;

const UI: &str = "crates/ui-egui/src/";
/// The dialogs and the panel modules outside [`UI`]. Rows of [`ICONS_RS`] name constants of these.
const DIALOGS: &str = "crates/ui-dialogs/src/";
const ICONS_RS: &str = "crates/ui-egui/src/custom_toolbars/icons.rs";
const TEXT: &str = "crates/ui-egui/src/custom_toolbars/text_buttons.txt";
const EDITOR: &str = "crates/ui-egui/src/shortcut_editor.rs";
const PALETTE: &str = "crates/ui-egui/src/palette.rs";
const TREE: &str = "crates/ui-egui/src/menus/tree.rs";
const STATE: &str = "crates/ui-egui/src/state.rs";
const ALIGN: &str = "crates/ui-egui/src/panels/align.rs";
const PATHFINDER: &str = "crates/ui-egui/src/panels/pathfinder.rs";
const OPTION_ROWS: &str = "crates/ui-egui/src/panels/option_rows.rs";
const VARIABLES: &str = "crates/ui-dialogs/src/variables.rs";
const PROPERTIES: &str = "crates/ui-egui/src/panels/properties.rs";
const QUICK_ACTIONS: &str = "crates/ui-egui/src/panels/properties/quick_actions.rs";
const ICON_DATA: &str = "crates/ui-egui/src/icon_data.rs";
const APP_ICONS: &str = "crates/ui-egui/src/icons.rs";
const CURSORS: &str = "crates/ui-egui/src/cursors.rs";
const ENGINE: &str = "crates/engine/src/cmd.rs";
const EFFECTS: &str = "crates/effects/src/catalog.rs";
const EFFECT_GROUP: &str = "crates/effects/src/group.rs";
const EFFECT_COLOR: &str = "crates/effects/src/addons/color.rs";
const EFFECT_HALFTONE: &str = "crates/effects/src/addons/halftone.rs";
const EFFECT_PATH: &str = "crates/effects/src/addons/path.rs";
const DRAWINGS: &str = "assets/icons/";
/// The document's types. Some of them declare the last number of a numbered family.
const DOC: &str = "crates/doc/src/";

/// The framework's crate that holds the shared icon catalog, `icons/icons.toml`.
const CATALOG: &str = "craft-ui-contract";

/// Results that the Command Palette leaves out, as `drafts` of [`PALETTE`] does.
const NO_RESULT: &[&str] = &["help.commandPalette", "plugin.dialog", "ui.runInstalledScript"];

/// Commands whose menu rows a toolbar does not hold, as `left_out` of `custom_toolbars/items.rs` says: the
/// languages and the user's own things. An effect's row has the id `effect:<id>`, which the effects
/// catalog gives.
const LEFT_OUT: &[&str] =
    &["app.language", "effect.apply", "effect.dialog", "file.openWith", "plugin.dialog", "ui.actionStudio.playEntry", "window.toolbar.custom"];

/// The effect that the rows of SVG filters apply, which is no row of its own.
const SVG_FILTER: &str = "svg.filter";

/// The files, without their extension, and the folders of the bars whose buttons need an icon, in [`UI`] or [`DIALOGS`].
const BARS: &[&str] = &[
    "chrome/control_bar",
    "canvas/alternates_bar",
    "canvas/context_widget",
    "canvas/contour_bar",
    "canvas/quick_pen_bar",
    "canvas/task_bar",
    "panels/properties",
];

/// Buttons of [`BARS`] that show a word by design.
struct Words {
    why: &'static str,
    /// The file in [`UI`] or [`DIALOGS`].
    file: &'static str,
    /// The labels, as the source writes them.
    labels: &'static [&'static str],
}

const WIDE: &str = "a command button as wide as its row or half of it";
const VALUE: &str = "a button that shows the current choice or the title of the menu it opens";

const WORD_BUTTONS: &[Words] = &[
    Words { why: "a button that opens a dialog", file: "chrome/control_bar.rs", labels: &[r#"tl!("Document Setup")"#, r#"tl!("Preferences")"#] },
    Words { why: "the button that ends the edit", file: "canvas/contour_bar.rs", labels: &[r#"tl!("Bake")"#] },
    Words {
        why: "the corner styles are named in the Contour bar",
        file: "canvas/contour_bar.rs",
        labels: &[r#"tl!("Sharp")"#, r#"tl!("Round")"#, r#"tl!("Square")"#],
    },
    Words { why: WIDE, file: "panels/properties.rs", labels: &[r#"tl!("Edit Clipping Path")"#, r#"tl!("Edit Contents")"#] },
    Words { why: "the letters are the drawing", file: "panels/properties/appearance_section.rs", labels: &[r#""fx""#] },
    Words { why: WIDE, file: "panels/properties/appearance_section.rs", labels: &[r#""select.globalEdit""#] },
    Words {
        why: WIDE,
        file: "panels/properties/artboard_sections.rs",
        labels: &[r#"tl!("New Artboard")"#, r#"tl!("Delete Artboard")"#, r#"tl!("Exit")"#, r#"tl!("Rearrange All")"#],
    },
    Words { why: VALUE, file: "panels/properties/artboard_sections.rs", labels: &["current.clone()"] },
    Words { why: WIDE, file: "panels/properties/document_sections.rs", labels: &[r#"tl!("Document Setup")"#, r#"tl!("Edit Artboards")"#] },
    Words {
        why: WIDE,
        file: "panels/properties/graph.rs",
        labels: &[r#"tl!("Graph Type…")"#, r#"tl!("Graph Data…")"#, r#"tl!("Column…")"#, r#"tl!("Marker…")"#],
    },
    Words {
        why: "the grid styles are named in Grid Options",
        file: "panels/properties/grid_options.rs",
        labels: &[r#"tl!("Lines")"#, r#"tl!("Dots")"#],
    },
    Words {
        why: WIDE,
        file: "panels/properties/object_sections.rs",
        labels: &["action.label()", "label", r#"tl!("Replace…")"#, r#"tl!("Links")"#, r#"tl!("Image Trace")"#, r#"tl!("Detach")"#],
    },
    Words { why: WIDE, file: "panels/properties/tool_section.rs", labels: &[r#"tl!("Tool Options…")"#] },
];

/// `cargo xtask icons`: fails when a button has no icon, or an icon is missing, unused, shared, too small or larger
/// than its box.
pub fn run(root: &Path) -> Result<(), String> {
    let files = crate::repo_files(root)?;
    let declares = |path: &&String| is_source(path);
    let drawing = |path: &&String| path.starts_with(DRAWINGS) && path.ends_with(".svg");
    let sources = read_all(root, &files.iter().filter(declares).cloned().collect::<Vec<_>>())?;
    let drawings = read_all(root, &files.iter().filter(drawing).cloned().collect::<Vec<_>>())?;
    let limit = |path: &&String| path.starts_with(DOC) && path.ends_with(".rs") && !is_test_file(path);
    let limits = read_all(root, &files.iter().filter(limit).cloned().collect::<Vec<_>>())?;
    let text = std::fs::read_to_string(root.join(TEXT)).map_err(|e| moved(&format!("{TEXT} was not read ({e})"), TEXT))?;
    let input = Input {
        sources: &sources,
        limits: &limits,
        drawings: drawings.iter().map(|(path, svg)| (path.as_str(), svg.as_str())).collect(),
        framework: framework_icons(root)?,
        text: &text,
        words: WORD_BUTTONS,
    };
    let Checked { commands, mut hits } = check(&input)?;
    hits.extend(ink::hits(&drawings, ink::SMALL));
    if hits.is_empty() {
        println!("icons: the {commands} command buttons a toolbar can hold, the panels and the bars have their icons");
        println!("icons: the {} drawings of {DRAWINGS} fill their box", drawings.len());
        return Ok(());
    }
    Err(format!("icons: {} problem(s):\n  {}", hits.len(), hits.join("\n  ")))
}

/// Whether the step reads the file: the code of the interface, the effects and the engine.
fn is_source(path: &str) -> bool {
    let source = in_interface(path).is_some() || path.starts_with("crates/effects/src/") || path.starts_with("crates/engine/src/");
    source && path.ends_with(".rs") && !is_test_file(path)
}

/// The path of a file of the interface inside [`UI`] or [`DIALOGS`]. None for any other file.
fn in_interface(path: &str) -> Option<&str> {
    path.strip_prefix(UI).or_else(|| path.strip_prefix(DIALOGS))
}

/// Whether a file of the interface belongs to an entry of [`BARS`].
fn in_bar(path: &str, bar: &str) -> bool {
    path.strip_prefix(bar).is_some_and(|rest| rest == ".rs" || rest.starts_with('/'))
}

/// The error for a file, or for a list or a function in it, that is not where a constant of this step says.
fn moved(problem: &str, path: &str) -> String {
    let declared = if path == crate::ui_commands::SOURCE { "xtask/src/ui_commands.rs" } else { file!() };
    format!("icons: {problem}. If it moved, correct the path `{path}` in {declared}. `is_source` in {} has the crates that the step reads", file!())
}

/// The names of the framework's icons, from the checkout that Cargo builds.
fn framework_icons(root: &Path) -> Result<BTreeSet<String>, String> {
    let metadata = crate::pdf_deps::resolved(root)?;
    let packages = metadata.get("packages").and_then(Value::as_array).into_iter().flatten();
    let mut catalog = packages.filter(|package| package.get("name").and_then(Value::as_str) == Some(CATALOG));
    let manifest = catalog.find_map(|package| package.get("manifest_path")?.as_str());
    let folder = manifest.and_then(|manifest| Path::new(manifest).parent()).ok_or_else(|| format!("icons: no package {CATALOG}"))?;
    let path = folder.join("icons/icons.toml");
    let toml = std::fs::read_to_string(&path).map_err(|e| format!("icons: {}: {e}", path.display()))?;
    let names = names_in(&toml);
    if names.is_empty() { Err(format!("icons: {} names no icon", path.display())) } else { Ok(names) }
}

/// The `name = "…"` of each icon of the framework's catalog.
fn names_in(toml: &str) -> BTreeSet<String> {
    toml.lines().filter_map(|line| line.trim().strip_prefix("name = \"")?.strip_suffix('"')).map(str::to_owned).collect()
}

/// What [`check`] reads.
struct Input<'a> {
    /// The path and the text of each source.
    sources: &'a [(String, String)],
    /// The sources in [`DOC`], which are read only for the last numbers of the numbered families.
    limits: &'a [(String, String)],
    /// The SVG files of [`DRAWINGS`], by path.
    drawings: HashMap<&'a str, &'a str>,
    framework: BTreeSet<String>,
    /// The contents of [`TEXT`].
    text: &'a str,
    words: &'a [Words],
}

#[derive(Debug)]
struct Checked {
    /// How many command buttons were checked.
    commands: usize,
    /// What is wrong, each with its place and what to do.
    hits: Vec<String>,
}

/// Checks the icons. An error when a list is not where this file says.
fn check(input: &Input) -> Result<Checked, String> {
    let app = App {
        files: parallel::map(input.sources, |(path, src)| File::new(path, src)),
        limits: parallel::map(input.limits, |(path, src)| File::new(path, src)),
    };
    let mut hits = vec![];
    let icons = app.icons(&mut hits)?;
    let rows = app.menu_rows();
    let held = app.held(input.sources, &rows)?;
    hits.extend(app.commands_without_an_icon(&held, &icons, input.text)?);
    hits.extend(app.panels_without_an_icon(&rows)?);
    hits.extend(app.effects_without_an_icon(&icons)?);
    hits.extend(app.quick_actions_without_an_icon(&icons)?);
    hits.extend(app.bad_drawings(input, &icons)?);
    hits.extend(app.buttons_without_an_icon(input.words));
    Ok(Checked { commands: held.len(), hits })
}

/// The app's sources.
struct App<'a> {
    files: Vec<File<'a>>,
    /// The files of [`Input::limits`].
    limits: Vec<File<'a>>,
}

struct File<'a> {
    source: Source<'a>,
    lines: Lines,
    /// The test code.
    tests: Vec<Span>,
    /// The string constants, by name.
    consts: HashMap<String, String>,
}

/// The rows of the tables of [`ICONS_RS`].
struct Icons {
    /// The icon of each button, with its place, by the button's id.
    buttons: BTreeMap<String, (String, String)>,
    families: Vec<Family>,
    /// The commands of the Align and Pathfinder panels, whose buttons show the panels' icons.
    of_panels: BTreeSet<String>,
}

/// A numbered family, a row of `SLOT_ICONS`.
struct Family {
    /// The start of the ids, before the number.
    start: String,
    /// The last number that has the icon. The first is 1.
    last: usize,
    icon: String,
    at: String,
}

impl Family {
    /// Whether `id` is one of the family, as `slot` in [`ICONS_RS`] decides it.
    fn has(&self, id: &str) -> bool {
        let number = id.strip_prefix(self.start.as_str()).filter(|n| !n.starts_with('0') && n.bytes().all(|c| c.is_ascii_digit()));
        number.and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n <= self.last)
    }
}

impl Icons {
    /// Whether the button `id` has an icon, where a `*` in the id stands for a value that is not written out.
    fn has(&self, id: &str) -> bool {
        self.buttons.contains_key(id)
            || self.of_panels.contains(id)
            || self.families.iter().any(|family| family.has(id))
            || id.starts_with("object.align {")
            || id.starts_with("tool.select {")
            || (id.contains('*') && self.buttons.keys().any(|button| matches(id, button)))
    }
}

/// A row of the menu bar.
struct Row {
    id: String,
    /// Its params as the id of its button writes them, with `*` for a value that is not written out.
    /// Empty for none.
    params: String,
    /// The panel that a row of the Window menu shows.
    panel: Option<String>,
    /// Whether its label ends with `…`.
    opens: bool,
    at: String,
}

/// A button that a toolbar can hold.
struct Held {
    at: String,
    /// The command's id, when this is the command's only row and its params are not written out: the button
    /// then has that id, unless a loop makes several.
    alone: Option<String>,
}

/// The fields of a `json!({…})`. A value that is not written out is `None`.
type Params = BTreeMap<String, Option<String>>;

impl<'a> File<'a> {
    fn new(path: &'a str, src: &'a str) -> File<'a> {
        let source = Source::new(path, src);
        let tests = test_regions(path, &source.m, &tests_in(&source.m));
        let consts = command_specs::constants(src, &source.m);
        File { source, lines: Lines::new(src), tests, consts }
    }

    fn place(&self, at: usize) -> String {
        format!("{}:{}", self.source.path, self.lines.of(at))
    }

    /// Whether the file writes rows of the menu bar: a file of `menus/`, or one that imports the functions
    /// that make a row. The rows of right-click menus are not checked.
    fn has_menu_rows(&self) -> bool {
        let Some(path) = self.source.path.strip_prefix(UI) else { return false };
        if path == "menus/context.rs" || path.starts_with("canvas/") {
            return false;
        }
        let m = &self.source.m;
        let imports = |at: usize| {
            let end = statement_end(m, at);
            let makes = |name: &[u8]| !words(m, name, at, end).is_empty();
            contains(&m[at..end], b"crate::menus::") && (makes(b"c") || makes(b"cp") || makes(b"named"))
        };
        path.starts_with("menus/") || words(m, b"use", 0, m.len()).into_iter().any(imports)
    }

    /// The calls outside tests, with where each name starts.
    fn calls(&self) -> impl Iterator<Item = (usize, String, bool)> + '_ {
        calls_at(&self.source.m, 0, self.source.m.len()).into_iter().filter(move |(at, ..)| !in_regions(&self.tests, *at))
    }

    /// The parts of the tuple that is all of `span`.
    fn fields(&self, (from, _): Span) -> Vec<Span> {
        let m = &self.source.m;
        let close = matching(m, from).filter(|_| m[from] == b'(');
        close.map_or(vec![], |close| parts(m, split_args(m, from + 1, close)))
    }

    /// The body of the function `name`.
    fn function(&self, name: &str) -> Result<Span, String> {
        let path = self.source.path;
        self.source.function(name).ok_or_else(|| moved(&format!("{path} has no function `{name}`"), path))
    }

    /// The value of each constant `name` outside tests: of the type `owner`, or of no type. `None` for a value
    /// that is not a number.
    fn numbers(&self, owner: Option<&str>, name: &str) -> Vec<Option<usize>> {
        let m = &self.source.m;
        let declared = |at: &usize| {
            m[..*at].trim_ascii_end().ends_with(b"const") && !in_regions(&self.tests, *at) && impl_self_type(m, *at) == owner.map(str::as_bytes)
        };
        let value = |at: usize| {
            let end = statement_end(m, at);
            let equals = at + m[at..end].iter().position(|&c| c == b'=')?;
            let (from, to) = unborrowed(m, (equals + 1, end));
            whole(self.source.src.get(from..to)?)
        };
        words(m, name.as_bytes(), 0, m.len()).into_iter().filter(declared).map(value).collect()
    }
}

/// What `read` finds in the own file of the module `path`, else in the files in its folder, else in every file.
fn nearest<'f, 'a: 'f, T>(files: impl Iterator<Item = &'f File<'a>> + Clone, path: &[&str], read: impl Fn(&'f File<'a>) -> Vec<T>) -> Vec<T> {
    let module = format!("/{}", path.join("/"));
    let (own, inside) = (format!("{module}.rs"), format!("{module}/"));
    let places: [&dyn Fn(&str) -> bool; 3] = [&|path| path.ends_with(&own), &|path| path.contains(&inside), &|_| true];
    let mut found = places.into_iter().map(|place| files.clone().filter(|file| place(file.source.path)).flat_map(&read).collect::<Vec<T>>());
    found.find(|found| !found.is_empty()).unwrap_or_default()
}

/// The number that a decimal literal such as `25`, `1_000` or `25usize` writes.
fn whole(literal: &str) -> Option<usize> {
    literal.strip_suffix("usize").unwrap_or(literal).replace('_', "").parse().ok()
}

/// The parts of the tuple that is all of `span`. `None` for any other pattern or expression.
fn tuple(m: &[u8], span: Span) -> Option<Vec<Span>> {
    let (from, to) = unborrowed(m, span);
    let close = matching(m, from).filter(|close| m[from] == b'(' && close + 1 == to)?;
    Some(parts(m, split_args(m, from + 1, close)))
}

/// The part of a `let` pattern that gets the part of `value` at `at`: `second` for the `b` in
/// `(first, second) = (a, b)`. The whole pattern when one of the two is no tuple, and `None` for a part that
/// `..` leaves out.
fn bound(m: &[u8], mut pattern: Span, mut value: Span, at: usize) -> Option<Span> {
    while let (Some(names), Some(values)) = (tuple(m, pattern), tuple(m, value)) {
        let index = values.iter().position(|&(from, to)| (from..to).contains(&at))?;
        let rest = names.iter().position(|&(from, to)| &m[from..to] == b"..");
        // The names after a `..` count from the end.
        let name = match rest {
            Some(rest) if rest <= index => (index + names.len()).checked_sub(values.len()).filter(|&name| name > rest)?,
            _ => index,
        };
        (pattern, value) = (*names.get(name)?, values[index]);
    }
    Some(pattern)
}

/// `spans` without the space, the `&` and the attributes before them, less the empty ones.
fn parts(m: &[u8], spans: Vec<Span>) -> Vec<Span> {
    let bare = |span: Span| {
        let (mut from, to) = unborrowed(m, span);
        while from < to && m[from] == b'#' {
            let Some(close) = matching(m, skip_ws(m, from + 1)) else { break };
            from = skip_ws(m, close + 1).min(to);
        }
        (from, to)
    };
    spans.into_iter().map(bare).filter(|(from, to)| from < to).collect()
}

/// Whether `id` is `pattern`, where each `*` stands for any text.
fn matches(pattern: &str, id: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == id };
    let Some(mut left) = id.strip_prefix(start) else { return false };
    let Some((middle, end)) = rest.rsplit_once('*') else { return left.ends_with(rest) };
    for part in middle.split('*') {
        let Some(at) = left.find(part) else { return false };
        left = &left[at + part.len()..];
    }
    left.ends_with(end)
}

/// The params as the id of a button writes them.
fn key(params: Option<&Params>) -> String {
    let Some(params) = params else { return "{*}".to_owned() };
    if params.is_empty() {
        return String::new();
    }
    let fields: Vec<String> = params.iter().map(|(name, value)| format!("\"{name}\":{}", value.as_deref().unwrap_or("*"))).collect();
    format!("{{{}}}", fields.join(","))
}

impl App<'_> {
    fn file(&self, path: &str) -> Result<&File<'_>, String> {
        self.files.iter().find(|file| file.source.path == path).ok_or_else(|| moved(&format!("{path} was not found"), path))
    }

    /// The rows of the list `name` of a file: its value, or the last argument of the `T::new(…)` that is its value.
    fn table(&self, path: &str, name: &str) -> Result<(&File<'_>, Vec<Span>), String> {
        let file = self.file(path)?;
        let m = &file.source.m;
        let declared = |at: &usize| {
            let before = m[..*at].trim_ascii_end();
            before.ends_with(b"const") || before.ends_with(b"static")
        };
        let list = words(m, name.as_bytes(), 0, m.len()).into_iter().find(declared).and_then(|at| {
            let equals = at + m[at..].iter().position(|&c| c == b'=')?;
            let (mut open, _) = unborrowed(m, (equals + 1, m.len()));
            let path = m[open..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
            if m[open..open + path].ends_with(b"::new") {
                open = parts(m, arguments(m, open + path - 3)).last()?.0;
            }
            let close = matching(m, open).filter(|_| m[open] == b'[')?;
            Some(parts(m, split_args(m, open + 1, close)))
        });
        Ok((file, list.ok_or_else(|| moved(&format!("{path} has no list `{name}`"), path))?))
    }

    /// The texts of the list `name`: of its rows, or of the field at an index of each row.
    fn texts(&self, path: &str, name: &str, field: Option<usize>) -> Result<BTreeSet<String>, String> {
        let (file, rows) = self.table(path, name)?;
        let text = |row: Span| {
            let span = field.map_or(Some(row), |field| file.fields(row).get(field).copied());
            span.and_then(|span| self.text(file, span))
                .ok_or_else(|| format!("icons: {}: the text of this row of `{name}` is not read", file.place(row.0)))
        };
        rows.into_iter().map(text).collect()
    }

    /// The text of a string literal or a constant. A constant is looked for in the file, or in the modules
    /// that its path names, and then in every file: one that several of them declare differently is not read.
    fn text(&self, file: &File, span: Span) -> Option<String> {
        let (from, to) = unborrowed(&file.source.m, span);
        if let Some(text) = file.source.text(from, to) {
            return Some(text);
        }
        let mut path: Vec<&str> = file.source.src.get(from..to)?.split("::").map(str::trim).collect();
        if path.iter().any(|part| part.is_empty() || !part.bytes().all(is_ident)) {
            return None;
        }
        let name = path.pop()?;
        // The constant of a type (`Self::OPEN`) is one of the file's.
        path.retain(|part| !["crate", "self", "super"].contains(part) && !part.starts_with(|c: char| c.is_ascii_uppercase()));
        if path.is_empty()
            && let Some(text) = file.consts.get(name)
        {
            return Some(text.clone());
        }
        let found = nearest(self.files.iter(), &path, |file| file.consts.get(name).into_iter().collect());
        let (first, others) = found.split_first()?;
        others.iter().all(|text| text == first).then(|| (*first).clone())
    }

    /// The number of a literal or a constant. A constant is looked for as in [`Self::text`], and in
    /// [`App::limits`] too.
    fn number(&self, file: &File, span: Span) -> Option<usize> {
        let (from, to) = unborrowed(&file.source.m, span);
        let written = file.source.src.get(from..to)?;
        if let Some(number) = whole(written) {
            return Some(number);
        }
        let mut path: Vec<&str> = written.split("::").map(str::trim).collect();
        let name = path.pop()?;
        let mut found = if path.is_empty() { file.numbers(None, name) } else { vec![] };
        if found.is_empty() {
            let owner = path.pop_if(|part| part.starts_with(|c: char| c.is_ascii_uppercase()));
            path.retain(|part| !["crate", "self", "super"].contains(part));
            found = nearest(self.files.iter().chain(&self.limits), &path, |file| file.numbers(owner, name));
        }
        let first = *found.first()?;
        first.filter(|_| found.iter().all(|number| *number == first))
    }

    /// The icon name and where it is written.
    fn located_icon(&self, file: &File<'_>, span: Span) -> Option<(String, String)> {
        let icon = self.text(file, span)?;
        Some((icon, file.place(unborrowed(&file.source.m, span).0)))
    }

    /// The fields of `json!({…})`, none for a `Null`. `None` for any other expression.
    fn params(&self, file: &File, span: Span) -> Option<Params> {
        let m = &file.source.m;
        let (from, to) = unborrowed(m, span);
        if m[from..to].ends_with(b"Null") {
            return Some(Params::new());
        }
        let at = words(m, b"json", from, to).into_iter().next().filter(|&at| [&b""[..], b"serde_json::"].contains(&&m[from..at]))?;
        let (open, close) = macro_args(m, at)?;
        let object = skip_ws(m, open + 1);
        let end = matching(m, object).filter(|_| close + 1 == to && m[object] == b'{')?;
        let mut params = Params::new();
        for (from, to) in parts(m, split_args(m, object + 1, end)) {
            let colon = from + m[from..to].iter().position(|&c| c == b':')?;
            let value = unborrowed(m, (colon + 1, to));
            let written = file.source.src.get(value.0..value.1)?;
            let plain = written.parse::<i64>().is_ok() || ["true", "false"].contains(&written);
            let value = if plain { Some(written.to_owned()) } else { self.text(file, value).map(|text| Value::from(text).to_string()) };
            params.insert(self.text(file, (from, colon))?, value);
        }
        Some(params)
    }

    fn icons(&self, hits: &mut Vec<String>) -> Result<Icons, String> {
        let (file, rows) = self.table(ICONS_RS, "ICONS")?;
        let (_, families) = self.table(ICONS_RS, "SLOT_ICONS")?;
        let read = |row: Span, icon: usize| {
            let fields = file.fields(row);
            let text = |at: usize| fields.get(at).and_then(|&field| self.text(file, field));
            let place = file.place(row.0);
            let (Some(id), Some(icon)) = (text(0), text(icon)) else {
                return Err(format!("icons: {place}: the id or the icon of this row is not read"));
            };
            Ok((id, icon, place))
        };
        let mut buttons = BTreeMap::new();
        for row in rows {
            let (id, icon, place) = read(row, 1)?;
            match buttons.entry(id) {
                Entry::Occupied(first) => {
                    let (_, first_place) = first.get();
                    hits.push(format!("{place}: `{}` already has an icon at {first_place}. Remove one of the rows", first.key()));
                }
                Entry::Vacant(entry) => {
                    entry.insert((icon, place));
                }
            }
        }
        let family = |row: Span| {
            let (start, icon, at) = read(row, 2)?;
            let last = file.fields(row).get(1).and_then(|&last| self.number(file, last));
            let last = last.ok_or_else(|| {
                format!("icons: {at}: the last number of `{start}` is not read. Write a decimal number, or a constant whose own value is one")
            })?;
            Ok::<_, String>(Family { start, last, icon, at })
        };
        let families = families.into_iter().map(family).collect::<Result<_, _>>()?;
        let mut of_panels = self.texts(ALIGN, "COMMANDS", Some(0))?;
        of_panels.extend(self.texts(ALIGN, "ALIGN_TO_COMMANDS", Some(0))?);
        for list in ["SHAPE_MODES", "PATHFINDERS"] {
            of_panels.extend(self.texts(PATHFINDER, list, Some(2))?.into_iter().map(|op| format!("object.pathfinder.{op}")));
        }
        Ok(Icons { buttons, families, of_panels })
    }

    /// The rows of the menu bar whose command id is written out.
    fn menu_rows(&self) -> Vec<Row> {
        let mut rows = vec![];
        for file in self.files.iter().filter(|file| file.has_menu_rows()) {
            let m = &file.source.m;
            let tree = file.source.path == TREE;
            for (at, name, method) in file.calls() {
                let args = parts(m, arguments(m, at));
                let (label, id, params) = match (name.as_str(), &args[..]) {
                    ("c" | "within_group", &[label, id]) if !method => (Some(label), id, None),
                    ("cp" | "named", &[label, id, params]) if !method => (Some(label), id, Some(params)),
                    ("with_params", &[id, params]) if tree && !method => (None, id, Some(params)),
                    ("panel", &[_, panel]) if tree && !method => {
                        let panel = self.text(file, panel);
                        rows.push(Row { id: "window.panel".into(), params: "{*}".into(), panel, opens: false, at: file.place(at) });
                        continue;
                    }
                    _ => continue,
                };
                let Some(id) = self.text(file, id) else { continue };
                let params = params.map_or(Some(Params::new()), |params| self.params(file, params));
                let panel = params.as_ref().and_then(|params| params.get("panel")?.as_deref()).map(|panel| panel.trim_matches('"').to_owned());
                let opens = label.and_then(|label| self.text(file, label)).is_some_and(|label| label.ends_with('…'));
                rows.push(Row { id, params: key(params.as_ref()), panel, opens, at: file.place(at) });
            }
        }
        rows
    }

    /// The buttons that a toolbar can hold, by id, less the tools, the panels and the effects: `can_hold` of
    /// `custom_toolbars/items.rs`.
    fn held(&self, sources: &[(String, String)], rows: &[Row]) -> Result<BTreeMap<String, Held>, String> {
        let mut by_id: HashMap<&str, Vec<&Row>> = HashMap::new();
        for row in rows {
            by_id.entry(&row.id).or_default().push(row);
        }
        let one_target = |rows: &[&Row]| rows.iter().all(|row| row.params == rows[0].params && !row.params.contains('*'));
        // Whether a menu row runs the command as a key press does: `a_menu_bar_item_runs` of the shortcut editor.
        let runs = |id: &str, params: &str| {
            by_id.get(id).is_some_and(|rows| {
                rows.iter().any(|row| row.params.is_empty()) || (one_target(rows) && (rows[0].opens || !params_doc::names_a_required_field(params)))
            })
        };
        let answers = self.texts(EDITOR, "UI_ANSWERS", None)?;
        let mut held: BTreeMap<String, Held> = BTreeMap::new();
        let interface = self.interface_commands()?;
        let mut left_out = self.texts(ENGINE, "ALIASES", Some(0))?;
        left_out.extend(self.texts(PALETTE, "WRAPPED", Some(0))?);
        let picks = self.texts(PALETTE, "PICK_RUNS", None)?;
        let needs = self.texts(EDITOR, "NEEDS_A_PARAM", None)?;
        let opened = self.dialogs_of_variables()?;
        let (codes, specs) = command_specs::specs(sources);
        let tests: Vec<Vec<Span>> = codes.iter().map(|code| test_regions(&code.path, &code.m, &tests_in(&code.m))).collect();
        let lines: Vec<Lines> = codes.iter().map(|code| Lines::new(&code.src)).collect();
        for spec in &specs {
            let (id, code) = (spec.id.as_str(), &codes[spec.code]);
            let needs_a_value = answers.contains(id)
                || (!spec.shortcut
                    && !runs(id, &spec.text)
                    && !opened.contains(id)
                    && (spec.query || needs.contains(id) || params_doc::names_a_required_field(&spec.text)));
            let listed = !left_out.contains(id) && !interface.contains_key(id) && (!needs_a_value || picks.contains(id));
            if listed && !in_regions(&tests[spec.code], spec.at) {
                let at = format!("{}:{}", code.path, code.used_at.unwrap_or_else(|| lines[spec.code].of(spec.at)));
                held.entry(id.to_owned()).or_insert(Held { at, alone: None });
            }
        }

        let mut alone_listed = self.texts(EDITOR, "KEY_ONLY_UI", None)?;
        alone_listed.extend(self.option_rows()?);
        for (id, (shortcut, params, at)) in &interface {
            let on_its_own = *shortcut || params.starts_with("{}") || params.starts_with("{path?") || alone_listed.contains(id);
            let needs_params = params_doc::names_a_required_field(params) && !runs(id, params) && !on_its_own;
            if !needs_params && !answers.contains(id) && !NO_RESULT.contains(&id.as_str()) {
                held.entry(id.clone()).or_insert(Held { at: at.clone(), alone: None });
            }
        }

        let results: BTreeSet<String> = held.keys().cloned().collect();
        for row in rows {
            let font = row.id == "text.setStyle" && !row.params.contains("\"size\"");
            if row.id == "window.panel" || font || LEFT_OUT.contains(&row.id.as_str()) {
                continue;
            }
            let of_command = &by_id[row.id.as_str()];
            // A command whose rows all give the same params has its own id.
            if row.params.is_empty() || (results.contains(&row.id) && one_target(of_command)) {
                held.entry(row.id.clone()).or_insert(Held { at: row.at.clone(), alone: None });
            } else {
                let alone = (of_command.len() == 1 && row.params.contains('*')).then(|| row.id.clone());
                held.entry(format!("{} {}", row.id, row.params)).or_insert(Held { at: row.at.clone(), alone });
            }
        }
        Ok(held)
    }

    /// The commands of `UI_COMMANDS`, by id: whether each has a default shortcut, its params doc and its place.
    fn interface_commands(&self) -> Result<BTreeMap<String, (bool, String, String)>, String> {
        let (file, rows) = self.table(crate::ui_commands::SOURCE, "UI_COMMANDS")?;
        let mut commands = BTreeMap::new();
        for row in rows {
            let texts: Option<Vec<String>> = file.fields(row).into_iter().map(|field| self.text(file, field)).collect();
            let Some([id, _, shortcut, params]) = texts.as_deref().and_then(|texts| texts.first_chunk::<4>()) else {
                return Err(format!("icons: {}: this row of `UI_COMMANDS` is not read", file.place(row.0)));
            };
            commands.insert(id.clone(), (!shortcut.is_empty(), params.clone(), file.place(row.0)));
        }
        Ok(commands)
    }

    /// The commands of the Show and Hide rows of panel menus.
    fn option_rows(&self) -> Result<BTreeSet<String>, String> {
        let (file, rows) = self.table(OPTION_ROWS, "ROWS")?;
        let m = &file.source.m;
        let id = |(from, to): Span| {
            let open = from + m[from..to].iter().position(|&c| c == b'{')?;
            let fields = parts(m, split_args(m, open + 1, matching(m, open)?));
            let (from, to) = fields.into_iter().find(|&(from, to)| m[from..to].starts_with(b"id:"))?;
            self.text(file, (from + "id:".len(), to))
        };
        let unread = |row: Span| format!("icons: {}: the id of this row is not read", file.place(row.0));
        rows.into_iter().map(|row| id(row).ok_or_else(|| unread(row))).collect()
    }

    /// The commands of the Variables panel that open a dialog for their values.
    fn dialogs_of_variables(&self) -> Result<BTreeSet<String>, String> {
        let file = self.file(VARIABLES)?;
        let (from, to) = file.function("opened")?;
        let texts = literals_in(file.source.src.as_bytes(), &file.source.m, from, to);
        // The other literals are the titles of the dialogs.
        Ok(texts.into_iter().filter_map(|text| String::from_utf8(text).ok()).filter(|text| text.contains('.')).collect())
    }

    fn commands_without_an_icon(&self, held: &BTreeMap<String, Held>, icons: &Icons, text: &str) -> Result<Vec<String>, String> {
        let (mut hits, mut entries, mut why) = (vec![], vec![], false);
        for (line, entry) in text.lines().map(str::trim).enumerate().filter(|(_, line)| !line.is_empty() && !line.starts_with('#')) {
            if let Some(reason) = entry.strip_prefix("reason:") {
                why = !reason.trim().is_empty();
            } else if why {
                entries.push((line + 1, entry, false));
            } else {
                hits.push(format!("{TEXT}:{}: `{entry}` has no `reason:` line before it", line + 1));
            }
        }
        for (id, button) in held {
            if icons.has(id) {
                continue;
            }
            // A loop can make several buttons of the command's only row. They then show text and have an entry.
            let mut listed = button.alone.as_deref().is_some_and(|id| icons.has(id));
            for (_, _, used) in entries.iter_mut().filter(|(_, entry, _)| matches(entry, id)) {
                (listed, *used) = (true, true);
            }
            if !listed {
                hits.push(format!(
                    "{}: `{id}` has no icon, so a custom toolbar shows its label. Draw {DRAWINGS}dc-<name>.svg, list it in ASSETS.md, and add it to `COMMAND_DRAWINGS` and `ICONS` in {ICONS_RS}",
                    button.at
                ));
            }
        }
        // A menu row whose id is not written out can need an entry that no button here does. An entry is out of date
        // when its button has an icon now, or when no source names its command.
        let named: BTreeSet<&str> = self.files.iter().flat_map(File::strings).map(|(_, text)| text).collect();
        for (line, entry, _) in entries.iter().filter(|(_, _, used)| !used) {
            let command = entry.split(' ').next().unwrap_or(entry);
            if held.keys().any(|id| matches(entry, id)) || !named.contains(command) {
                hits.push(format!("{TEXT}:{line}: no button without an icon is `{entry}`. Remove the entry"));
            }
        }
        Ok(hits)
    }

    /// The arms of the `match` of `action_icon`: the ids of the Quick Actions, their icon and its place.
    fn quick_action_icons(&self) -> Result<Vec<(Vec<String>, String, String)>, String> {
        let file = self.file(QUICK_ACTIONS)?;
        let m = &file.source.m;
        let (from, to) = file.function("action_icon")?;
        let mut arms = vec![];
        for at in words(m, b"match", from, to) {
            let Some(open) = m[at..to].iter().position(|&c| c == b'{').map(|i| at + i) else { continue };
            for (from, to) in split_args(m, open + 1, matching(m, open).unwrap_or(to)) {
                let Some(arrow) = m[from..to].windows(2).position(|pair| pair == b"=>").map(|i| from + i) else { continue };
                let (mut ids, mut start) = (vec![], from);
                for id in m[from..arrow].split(|&c| c == b'|') {
                    ids.extend(self.text(file, (start, start + id.len())));
                    start += id.len() + 1;
                }
                if let Some((icon, place)) = self.located_icon(file, (arrow + 2, to)) {
                    arms.push((ids, icon, place));
                }
            }
        }
        Ok(arms)
    }

    /// The default Quick Actions, which are not all buttons of a toolbar, without an icon there or in
    /// `action_icon`.
    fn quick_actions_without_an_icon(&self, icons: &Icons) -> Result<Vec<String>, String> {
        let drawn: BTreeSet<String> = self.quick_action_icons()?.into_iter().flat_map(|(ids, ..)| ids).collect();
        let file = self.file(PROPERTIES)?;
        let list = file.function("default_actions")?;
        let mut hits = vec![];
        for (at, ..) in file.calls().filter(|(at, name, method)| in_regions(&[list], *at) && name == "add" && !method) {
            // `add(shown, label, command)`.
            let Some(id) = arguments(&file.source.m, at).get(2).and_then(|&id| self.text(file, id)) else { continue };
            if !icons.has(&id) && !drawn.contains(&id) {
                hits.push(format!("{}: the Quick Action `{id}` has no icon. Add it to `ICONS` in {ICONS_RS}", file.place(at)));
            }
        }
        Ok(hits)
    }

    /// The id, the icon and the place of each panel that the icon column can show.
    fn panels(&self) -> Result<Vec<(String, String, String)>, String> {
        let (file, mut rows) = self.table(STATE, "ICON_PANELS")?;
        let m = &file.source.m;
        // The arms of `DockTab::info`.
        let (from, to) = file.function("info")?;
        rows.extend(m[from..to].windows(2).enumerate().filter(|(_, pair)| *pair == b"=>").map(|(at, _)| (skip_ws(m, from + at + 2), to)));
        let read = |row: Span| {
            let fields = file.fields(row);
            fields
                .first()
                .and_then(|&span| self.text(file, span))
                .zip(fields.get(2).and_then(|&span| self.located_icon(file, span)))
                .map(|(id, (icon, place))| (id, icon, place))
                .ok_or_else(|| format!("icons: {}: the id or the icon of this panel is not read", file.place(row.0)))
        };
        rows.into_iter().map(read).collect()
    }

    fn panels_without_an_icon(&self, rows: &[Row]) -> Result<Vec<String>, String> {
        let panels = self.panels()?;
        let shown = rows.iter().filter(|row| row.id == "window.panel").filter_map(|row| Some((row.panel.as_ref()?, &row.at)));
        let missing = shown.filter(|(panel, _)| !panels.iter().any(|(id, ..)| id == *panel));
        Ok(missing.map(|(panel, at)| format!("{at}: the panel `{panel}` has no icon. Add it to `ICON_PANELS` in {STATE}")).collect())
    }

    fn effects_without_an_icon(&self, icons: &Icons) -> Result<Vec<String>, String> {
        let mut hits = vec![];
        let mut check = |file: &File<'_>, span, at| {
            let Some(id) = self.text(file, span) else { return };
            if id != SVG_FILTER && !icons.buttons.contains_key(&format!("effect:{id}")) {
                hits.push(format!("{}: the effect `{id}` has no icon. Add `effect:{id}` to `ICONS` in {ICONS_RS}", file.place(at)));
            }
        };
        for (path, function, makers) in
            [(EFFECTS, "effect_catalog", &["g", "r"][..]), (EFFECT_COLOR, "catalog", &["e"]), (EFFECT_PATH, "catalog", &["entry"])]
        {
            let file = self.file(path)?;
            let body = file.function(function)?;
            for (at, ..) in file.calls().filter(|(at, name, method)| !method && in_regions(&[body], *at) && makers.contains(&name.as_str())) {
                if let Some(&span) = arguments(&file.source.m, at).first() {
                    check(file, span, at);
                }
            }
        }
        let (group, rows) = self.table(EFFECT_GROUP, "PATHFINDER_EFFECTS")?;
        for row in rows {
            if let Some(&span) = group.fields(row).first() {
                check(group, span, row.0);
            }
        }
        self.warp_effects(&mut check)?;
        let halftone = self.file(EFFECT_HALFTONE)?;
        let m = &halftone.source.m;
        let (from, to) = halftone.function("catalog")?;
        for at in words(m, b"EffectInfo", from, to) {
            let open = skip_ws(m, at + "EffectInfo".len());
            let Some(close) = matching(m, open).filter(|_| m[open] == b'{') else { continue };
            for (from, to) in parts(m, split_args(m, open + 1, close)) {
                let Some(value) = m[from..to].strip_prefix(b"id").and_then(|field| field.trim_ascii_start().strip_prefix(b":")) else { continue };
                check(halftone, (to - value.len(), to), from);
            }
        }
        Ok(hits)
    }

    /// The Warp loop maps the suffixes in `WARP_STYLES` to full IDs in `match suffix`.
    fn warp_effects(&self, mut check: impl FnMut(&File<'_>, Span, usize)) -> Result<(), String> {
        let file = self.file(EFFECTS)?;
        let m = &file.source.m;
        let mut suffixes = self.texts(EFFECTS, "WARP_STYLES", Some(0))?;
        let open = words(m, b"suffix", 0, m.len()).into_iter().find(|&at| m[..at].trim_ascii_end().ends_with(b"match"));
        let Some(open) = open.map(|at| skip_ws(m, at + "suffix".len())) else { return Ok(()) };
        let Some(close) = matching(m, open).filter(|_| m[open] == b'{') else { return Ok(()) };
        for (from, to) in split_args(m, open + 1, close) {
            let Some(arrow) = m[from..to].windows(2).position(|pair| pair == b"=>").map(|i| from + i) else { continue };
            if self.text(file, (from, arrow)).is_some_and(|suffix| suffixes.remove(&suffix))
                || (m[from..arrow].trim_ascii() == b"_" && !suffixes.is_empty())
            {
                check(file, (arrow + 2, to), skip_ws(m, from));
            }
        }
        Ok(())
    }

    /// Icons that no set has or that two buttons share, and drawings that are missing, unused or alike.
    fn bad_drawings(&self, input: &Input, icons: &Icons) -> Result<Vec<String>, String> {
        let mut hits = vec![];
        let (file, rows) = self.table(ICONS_RS, "COMMAND_DRAWINGS")?;
        let mut drawn = BTreeMap::new();
        for row in rows {
            let fields = file.fields(row);
            let (Some(name), Some(&(from, to))) = (fields.first().and_then(|&name| self.text(file, name)), fields.get(1)) else {
                return Err(format!("icons: {}: this row of `COMMAND_DRAWINGS` is not read", file.place(row.0)));
            };
            if !file.source.src[from..to].contains(&format!("/{name}.svg\"")) {
                hits.push(format!("{}: `{name}` is not the drawing {DRAWINGS}{name}.svg", file.place(row.0)));
            }
            drawn.insert(name, file.place(row.0));
        }

        let mut names = input.framework.clone();
        for (path, list) in [(ICON_DATA, "ICONS"), (ICON_DATA, "LUCIDE_ICONS"), (APP_ICONS, "CLASSIC"), (CURSORS, "CURSOR_ICONS")] {
            names.extend(self.texts(path, list, Some(0))?);
        }
        names.extend(drawn.keys().cloned());
        let mut literals = vec![];
        for file in self.files.iter().filter(|file| in_interface(file.source.path).is_some()) {
            let m = &file.source.m;
            for (at, ..) in file.calls().filter(|(at, name, _)| name == "new" && m[..*at].ends_with(b"IconId::")) {
                let id = arguments(m, at).first().map(|&id| unborrowed(m, id));
                if let Some((from, to)) = id
                    && let Some(icon) = file.source.text(from, to)
                {
                    literals.push((icon, file.place(from)));
                }
            }
            for (at, text) in file.strings() {
                if text
                    .strip_prefix("dc-")
                    .is_some_and(|name| !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'))
                    && !names.contains(text)
                {
                    literals.push((text.to_owned(), file.place(at)));
                }
            }
        }
        for (path, list, field) in [
            (PATHFINDER, "SHAPE_MODES", Some(0)),
            (PATHFINDER, "PATHFINDERS", Some(0)),
            (ALIGN, "ALIGN", Some(0)),
            (ALIGN, "ALIGN_OUTSIDE", Some(0)),
            (ALIGN, "DISTRIBUTE", Some(0)),
            (ALIGN, "PUSH", Some(0)),
            (ALIGN, "BAR_ALIGN", None),
        ] {
            let (file, rows) = self.table(path, list)?;
            for row in rows {
                let span = field.map_or(Some(row), |field| file.fields(row).get(field).copied());
                let Some(named) = span.and_then(|span| self.located_icon(file, span)) else {
                    return Err(format!("icons: {}: the icon of this row of `{list}` is not read", file.place(row.0)));
                };
                literals.push(named);
            }
        }
        let of_buttons = icons.buttons.values().cloned().chain(icons.families.iter().map(|family| (family.icon.clone(), family.at.clone())));
        let of_buttons: Vec<(String, String)> = of_buttons.collect();
        let of_panels = self.panels()?.into_iter().map(|(_, icon, at)| (icon, at));
        let of_actions = self.quick_action_icons()?.into_iter().map(|(_, icon, at)| (icon, at));
        let mut missing = BTreeSet::new();
        for (icon, at) in of_buttons.iter().cloned().chain(of_panels).chain(of_actions).chain(literals) {
            if !names.contains(&icon) && missing.insert((icon.clone(), at.clone())) {
                hits.push(format!(
                    "{at}: no icon is called `{icon}`: neither the app nor the framework draws it. Correct the name, or add the drawing"
                ));
            }
        }

        let mut first: HashMap<&str, &str> = HashMap::new();
        for (icon, at) in &of_buttons {
            if let Some(other) = first.insert(icon, at) {
                hits.push(format!("{at}: `{icon}` is already the icon of the button at {other}. Give each button its own"));
            }
        }
        let mut alike: HashMap<&str, &str> = HashMap::new();
        for (name, at) in &drawn {
            if !first.contains_key(name.as_str()) {
                hits.push(format!(
                    "{at}: no row of `ICONS` or `SLOT_ICONS` uses `{name}`. Remove the drawing or add a command row. Drawings for other buttons belong in `icon_data.rs`"
                ));
            }
            match input.drawings.get(format!("{DRAWINGS}{name}.svg").as_str()) {
                None => hits.push(format!("{at}: {DRAWINGS}{name}.svg is not in the repository")),
                Some(svg) => {
                    if let Some(other) = alike.insert(svg.trim(), name) {
                        hits.push(format!("{at}: `{name}` is the same drawing as `{other}`"));
                    }
                }
            }
        }
        Ok(hits)
    }

    /// The buttons of [`BARS`] that show only text.
    fn buttons_without_an_icon(&self, by_design: &[Words]) -> Vec<String> {
        let (mut hits, mut used) = (vec![], BTreeSet::new());
        for file in &self.files {
            let Some(path) = in_interface(file.source.path) else { continue };
            if !BARS.iter().any(|bar| in_bar(path, bar)) {
                continue;
            }
            let segmented = file.segmented_entries();
            for (at, name, method) in file.calls() {
                if method || !["new", "command"].contains(&name.as_str()) {
                    continue;
                }
                let Some(label) = file.label_without_an_icon(at, name.len(), &segmented) else { continue };
                let mut listed = by_design.iter().filter(|words| words.file == path).flat_map(|words| words.labels);
                match listed.find(|listed| **listed == label) {
                    Some(listed) => _ = used.insert((path, *listed)),
                    None => hits.push(format!(
                        "{}: the button `{label}` has no icon. Add `.icon(…)`, or list it in `WORD_BUTTONS` of {} when it shows a word by design",
                        file.place(at),
                        file!()
                    )),
                }
            }
        }
        for words in by_design {
            for label in words.labels.iter().filter(|label| !used.contains(&(words.file, **label))) {
                hits.push(format!(
                    "{}: `WORD_BUTTONS` lists `{label}` ({}), and {} of the interface has no such button without an icon",
                    file!(),
                    words.why,
                    words.file
                ));
            }
        }
        hits.extend(self.bars_without_a_file());
        hits
    }

    /// The entries of [`BARS`] that no file of the interface belongs to, so that their buttons are not checked.
    fn bars_without_a_file(&self) -> impl Iterator<Item = String> + '_ {
        let found = |bar: &str| self.files.iter().filter_map(|file| in_interface(file.source.path)).any(|path| in_bar(path, bar));
        let missing = BARS.iter().filter(move |bar| !found(bar));
        missing.map(|bar| format!("{}: `BARS` lists `{bar}`, and the interface has no such file. If it moved, correct the entry", file!()))
    }
}

impl File<'_> {
    /// The arrays passed to `Segmented::new`, inline or through a local binding.
    fn segmented_entries(&self) -> Vec<Span> {
        let m = &self.source.m;
        let is_segmented = |at: usize| m[..at].strip_suffix(b"Segmented::").is_some_and(|head| head.last().is_none_or(|&c| !is_ident(c)));
        let entries = |at: usize| {
            let (from, to) = unborrowed(m, *arguments(m, at).get(2)?);
            let (from, to) = if m.get(from) == Some(&b'[') {
                (from, to)
            } else {
                let name = self.source.src.get(from..to)?;
                if !name.bytes().all(is_ident) {
                    return None;
                }
                let flow::Source::Let(value) = flow::source(m, &flow::callables(m), name, from)? else { return None };
                unborrowed(m, value)
            };
            (m.get(from) == Some(&b'[') && matching(m, from) == to.checked_sub(1)).then_some((from, to))
        };
        self.calls().filter(|(at, name, method)| !method && name == "new" && is_segmented(*at)).filter_map(|(at, ..)| entries(at)).collect()
    }

    /// The string literals outside tests and comments, with their offsets.
    fn strings(&self) -> Vec<(usize, &str)> {
        let m = &self.source.m;
        let mut strings = vec![];
        let mut at = 0;
        while let Some(open) = m[at..].iter().position(|&c| c == b'"').map(|i| at + i) {
            let Some(close) = m[open + 1..].iter().position(|&c| c == b'"').map(|i| open + 1 + i) else { break };
            if !in_regions(&self.tests, open) {
                strings.push((open, &self.source.src[open + 1..close]));
            }
            at = close + 1;
        }
        strings
    }

    /// Whether the first read of the button's binding in the block calls `.icon(…)`.
    fn gets_an_icon_later(&self, at: usize) -> bool {
        let m = &self.source.m;
        let lets = words(m, b"let", 0, at);
        let Some((from, end)) = lets.into_iter().rev().map(|from| (from, statement_end(m, from))).find(|&(_, end)| end > at) else { return false };
        let from = skip_ws(m, from + "let".len());
        let pattern = (from, matching(m, from).map_or(from, |close| close + 1));
        // The `=` after the pattern and its type.
        let Some(equals) = m[pattern.1..end].iter().position(|&c| c == b'=').map(|i| pattern.1 + i) else { return false };
        let Some((mut from, _)) = bound(m, pattern, (equals + 1, end), at) else { return false };
        if m[from..].starts_with(b"mut") && m.get(from + "mut".len()).is_some_and(u8::is_ascii_whitespace) {
            from = skip_ws(m, from + "mut".len());
        }
        let name = &m[from..from + m[from..].iter().take_while(|&&c| is_ident(c)).count()];
        let mut to = end;
        while to < m.len() && m[to] != b'}' {
            to = matching(m, to).unwrap_or(to) + 1;
        }
        !name.is_empty()
            && words(m, name, end, to)
                .into_iter()
                .map(|at| skip_ws(m, at + name.len()))
                .find(|&after| !is_assignment(m, after))
                .is_some_and(|after| m[after..].starts_with(b".icon("))
    }

    /// The source label of a button or segmented entry with no icon.
    fn label_without_an_icon(&self, at: usize, len: usize, segmented: &[Span]) -> Option<String> {
        let m = &self.source.m;
        let head = m[..at].strip_suffix(b"::")?;
        let kind = &head[head.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1)..];
        let label_index = match kind {
            b"Button" | b"ToggleButton" => 0,
            b"Entry" if in_regions(segmented, at) => 1,
            _ => return None,
        };
        let mut label = *arguments(m, at).get(label_index)?;
        let mut end = matching(m, skip_turbofish(m, skip_ws(m, at + len)))?;
        let mut shown = false;
        loop {
            let dot = skip_ws(m, end + 1);
            if m.get(dot) != Some(&b'.') {
                break;
            }
            let from = skip_ws(m, dot + 1);
            let name = m[from..].iter().take_while(|&&c| is_ident(c)).count();
            match &m[from..from + name] {
                b"icon" => return None,
                b"label" => label = *arguments(m, from).first()?,
                b"show" => shown = true,
                _ => {}
            }
            // A field (`.response`) ends the calls that set the button up.
            let Some(close) = matching(m, skip_turbofish(m, skip_ws(m, from + name))) else { break };
            end = close;
        }
        // A later `.icon(…)` is too late for a button that its own calls show.
        if !shown && self.gets_an_icon_later(at) {
            return None;
        }
        Some(self.source.src.get(label.0..label.1)?.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

#[cfg(test)]
mod tests;
