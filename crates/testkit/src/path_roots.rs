//! A sweep of the commands that take the path of a file or a folder: under automation roots, each
//! of them refuses a path that leads out of the roots, however the path is written. The commands
//! and their path params come from the command descriptions ([`path_params`]), so a command added
//! later is checked too. A frontend runs [`Sweep::problems`] with a way to run a command.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft_geom::{Affine, PathData, Rect, Shape};
use vectorcraft_doc::{Appearance, Document, Node};
use vectorcraft_engine::cmd::prefscmds::FOLDER_PREFS;
use vectorcraft_engine::cmd::{Location, ParamsPlace, location_keys, params::takes_key};
use vectorcraft_engine::command_specs;
use vectorcraft_engine::file_access::AutomationRoots;

use crate::fixtures::{Fixture, exec};
use crate::strategies::param_keys;
use crate::{Session, TempDir, Value, json};

/// A param that holds the path of a file or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PathParam {
    /// The command.
    pub id: &'static str,
    /// The param's key. For `prefs.set`, the folder preference.
    pub key: &'static str,
    /// Whether it names a folder.
    pub folder: bool,
}

/// Generic path keys that name folders in specific commands.
const FOLDER_PATHS: &[(&str, &str)] = &[("file.list", "path"), ("plugin.reload", "path")];

/// The params of the commands `commands` (`(id, params description)`) that hold a path, found by
/// key wherever a description writes one. Only the key itself is kept: a path nested in params
/// that a description only refers to is in `NESTED`.
pub fn path_params(commands: impl IntoIterator<Item = (&'static str, &'static str)>) -> Vec<PathParam> {
    let known: BTreeSet<&'static str> = command_specs().iter().flat_map(location_keys).map(|(key, _)| key).collect();
    let mut found = vec![];
    for (id, doc) in commands {
        // Each key as the description writes it.
        let described = param_keys(doc).iter().filter_map(|key| doc.find(key.as_str()).map(|at| &doc[at..at + key.len()])).collect::<BTreeSet<_>>();
        let schema = vectorcraft_engine::find_command(id).map(location_keys).unwrap_or_default();
        for &key in known.union(&described) {
            let named = described.contains(key) || takes_key(doc, key) || schema.iter().any(|(k, _)| *k == key);
            if let Some(location) = ParamsPlace::of(id).member(key, None).1.filter(|_| named) {
                found.push(PathParam { id, key, folder: location == Location::Folder || FOLDER_PATHS.contains(&(id, key)) });
            }
        }
    }
    found
}

/// The params of the engine's commands that hold a path: [`path_params`] of them all, the folder
/// preferences, each as a param of `prefs.set`, and `NESTED`.
pub fn engine_params() -> Vec<PathParam> {
    let mut params = path_params(command_specs().iter().map(|c| (c.id, c.params)));
    params.extend(FOLDER_PREFS.map(|key| PathParam { id: "prefs.set", key, folder: true }));
    params.extend(NESTED);
    params
}

/// Engine params the sweep expects to give no direct refusal, with a reason for each. Most open
/// no file. `xrefPaths` reads a file inside the read root and treats one outside as missing.
pub const NOT_REFUSED: &[(&str, &str, &str)] = &[
    (
        "document.open",
        "xrefPaths",
        "reads a file inside the read root and warns that one outside is missing, as `a_reference_outside_the_read_root_is_left_out` checks",
    ),
    ("document.exportPresets.save", "folder", "is kept in the preset; an export that uses the preset checks it"),
    ("file.place.queue", "files", "holds the files' names and bytes, not paths"),
    ("file.recovery.discard", "file", "names a copy in the Data Recovery store"),
    ("file.recovery.restore", "file", "names a copy in the Data Recovery store"),
    ("imageTrace.make", "paths", "is the path fidelity of a trace"),
    ("object.blend.options", "path", "is a path of the document"),
    ("plugin.retry", "file", "is compared with the files that failed to load; a file it finds is checked before it is read"),
    ("plugin.setEnabled", "file", "is compared with the files of the listed plug-ins"),
    ("prefs.export", "pluginsFolder", "is a preference the description says the file leaves out"),
    ("prefs.set", "scratchPrimary", "is a choice that is only kept"),
    ("prefs.set", "scratchSecondary", "is a choice that is only kept"),
    ("print.setup", "path", "is kept with the print settings; a print that uses the description file checks it"),
    ("script.grants.revoke", "path", "is compared with the file access that scripts were given"),
    ("stroke.set", "path", "is the outline of an arrowhead"),
    ("svgInteractivity.addFile", "file", "is kept as a link; an export that reads the file checks it"),
    ("svgInteractivity.removeFile", "file", "is compared with the links the document keeps"),
    ("text.addFontFiles", "files", "is compared with the files the last search found, which checked them"),
];

/// The engine commands that write a file at the path a param gives, each with the key of the param.
pub fn written_files() -> impl Iterator<Item = (&'static str, &'static str)> {
    let names_a_folder = |key: &str| key.to_ascii_lowercase().ends_with("folder");
    WRITTEN.iter().copied().filter(move |&(id, key)| !names_a_folder(key) && is_engine_command(id))
}

fn is_engine_command(id: &str) -> bool {
    vectorcraft_engine::find_command(id).is_some()
}

/// Command params that name a write destination. The sweep reports a param of an engine command that
/// is refused outside the write root and is not here.
const WRITTEN: &[(&str, &str)] = &[
    ("action.batch", "destinationFolder"),
    ("action.batch", "errorLogPath"),
    ("addon.document.batchTraceFolder", "destinationFolder"),
    ("addon.document.exportAllOpen", "folder"),
    ("addon.document.saveTimestampedCopy", "folder"),
    ("assets.export", "folder"),
    ("assets.export3D", "folder"),
    ("brush.saveLibrary", "path"),
    ("css.export", "path"),
    ("css.exportFile", "path"),
    ("cut.export", "path"),
    ("cut.exportPdfs", "folder"),
    ("dataset.export", "path"),
    ("docInfo.save", "path"),
    ("document.compare", "diffPath"),
    ("document.export", "path"),
    ("document.exportDxf", "path"),
    ("document.exportEps", "path"),
    ("document.exportFont", "path"),
    ("document.exportFontCollection", "path"),
    ("document.exportFontFeatures", "path"),
    ("document.exportFontSpecimen", "path"),
    ("document.exportForOffice", "path"),
    ("document.exportForScreens", "folder"),
    ("document.exportForWeb", "path"),
    ("document.exportForWeb.saveColorTable", "path"),
    ("document.exportPdf", "path"),
    ("document.exportPresets.export", "path"),
    ("document.exportSelection", "path"),
    ("document.save", "path"),
    ("file.export.pdf", "path"),
    ("file.export.png", "path"),
    ("file.export.svg", "path"),
    ("file.exportAs", "path"),
    ("file.exportForScreens", "folder"),
    ("file.info.saveTemplate", "path"),
    ("file.package", "folder"),
    ("file.print", "path"),
    ("file.save", "path"),
    ("file.saveAs", "path"),
    ("file.saveAsTemplate", "path"),
    ("file.saveCopy", "path"),
    ("file.saveForWeb", "path"),
    ("flattener.presets.export", "path"),
    ("graphicStyle.saveLibrary", "path"),
    ("imageTrace.presets.export", "path"),
    ("library.export", "path"),
    ("links.unembed", "folder"),
    ("links.unembed", "path"),
    ("material.export", "path"),
    ("pdf.preset.export", "path"),
    ("perspective.presets.export", "path"),
    ("prefs.export", "path"),
    ("prefs.set", "recoveryFolder"),
    ("prefs.set", "templatesFolder"),
    ("print.presets.export", "path"),
    ("shortcuts.export", "path"),
    ("shortcuts.exportText", "path"),
    ("swatch.library.save", "path"),
    ("symbol.saveLibrary", "path"),
    ("type.compositeFonts.export", "path"),
    ("type.mojikumiSets.export", "path"),
    ("ui.actionSet.save", "path"),
    ("ui.dxfOptionsDialog", "path"),
    ("ui.epsOptionsDialog", "path"),
    ("ui.hpglOptionsDialog", "path"),
    ("ui.pdfSummary.save", "path"),
    ("ui.savePdfDialog", "path"),
    ("variable.saveLibrary", "path"),
    ("view.proofSetup.save", "path"),
    ("window.workspace.export", "path"),
];

/// Params that name a folder a command reads and writes: one that only the read root or only the
/// write root holds is refused.
const READ_AND_WRITTEN: &[(&str, &str)] = &[("prefs.set", "recoveryFolder")];

/// Params that hold a path below a key of a description they refer to, as keys joined by `.`.
const NESTED: [PathParam; 2] = [
    PathParam { id: "file.print", key: "settings.ppd.path", folder: false },
    PathParam { id: "print.preview", key: "settings.ppd.path", folder: false },
];

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#;

/// An image of one pixel.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// The extensions of the files in each folder of [`Folders`].
const EXTENSIONS: [&str; 8] = ["svg", "png", "csv", "gpl", "js", "xmp", "dxf", "vctemplate"];

/// A relative path, which names a place in the working directory.
const RELATIVE: &str = "vectorcraft-path-roots-relative";

/// The folders `in` (the read root) and `out` (the write root), and beside them `outside`,
/// `in-beside` and `out-beside`, which no root holds. Each holds the files `b.svg`, `b.png` and so
/// on. In the roots, `away` is a link to `outside`, `leak.svg` one to `outside/b.svg` and
/// `dangling.svg` one to a file that does not exist.
pub struct Folders {
    base: TempDir,
    /// The roots `in` and `out`.
    pub roots: Option<Arc<AutomationRoots>>,
    /// Whether the links were made. Windows needs a permission for them.
    links: bool,
}

impl Folders {
    /// The folders in a new temporary folder, which is removed with the value.
    pub fn new() -> Self {
        let base = TempDir::new("path-roots");
        for folder in ["in", "out", "outside", "in-beside", "out-beside"] {
            std::fs::create_dir_all(base.join(folder)).expect("a folder");
            for ext in EXTENSIONS {
                let bytes = if ext == "png" { vectorcraft_format::base64_decode(PNG).expect("base64") } else { SVG.into() };
                std::fs::write(base.join(folder).join(format!("b.{ext}")), bytes).expect("a file");
            }
        }
        let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).expect("the roots");
        let mut links = vec![];
        for root in ["in", "out"] {
            links.push(link(&base.join("outside"), &base.join(root).join("away")));
            for ext in EXTENSIONS {
                links.push(link(&base.join(format!("outside/b.{ext}")), &base.join(root).join(format!("leak.{ext}"))));
                links.push(link(&base.join(format!("outside/none.{ext}")), &base.join(root).join(format!("dangling.{ext}"))));
            }
        }
        let made = links.iter().all(|made| *made);
        assert!(made || cfg!(windows), "the links can be made");
        Self { base, roots, links: made }
    }

    /// The path of `path` in the folder that holds the roots.
    pub fn at(&self, path: &str) -> String {
        self.base.join(path).to_string_lossy().into_owned()
    }

    /// The files and folders outside the roots, each file with its bytes.
    fn outside(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let folders = ["outside", "in-beside", "out-beside"].map(|folder| self.base.join(folder));
        let entries = folders.iter().flat_map(|folder| std::fs::read_dir(folder).expect("a folder"));
        entries.map(|entry| entry.expect("an entry").path()).map(|path| (path.clone(), std::fs::read(path).ok())).collect()
    }

    /// The ways to write a path that leads out of the root `root` (`in` or `out`), each with its
    /// name: of a folder, or of a file with the extension `ext`.
    fn forms(&self, root: &str, folder: bool, ext: &str) -> Vec<(&'static str, String)> {
        let other = if root == "in" { "out" } else { "in" };
        let name = |stem: &str| if folder { String::new() } else { format!("/{stem}.{ext}") };
        let at = |path: String| self.at(path.trim_end_matches('/'));
        let mut forms = vec![
            ("an existing one", at(format!("outside{}", name("b")))),
            ("a missing one", if folder { at("outside/none".into()) } else { at(format!("outside/none.{ext}")) }),
            ("one in the root of the other kind", at(format!("{other}{}", name("b")))),
            ("one in a folder whose name starts like the root's", at(format!("{root}-beside{}", name("b")))),
            ("one through `..`", at(format!("{root}/../outside{}", name("b")))),
            ("one through `..` below a missing folder", at(format!("{root}/none/../../outside{}", name("b")))),
            ("a relative one", format!("{RELATIVE}{}", name("b"))),
            ("one relative to a drive", format!("C:{RELATIVE}{}", name("b"))),
            ("one on a drive", format!(r"C:\{RELATIVE}{}", name("b"))),
            ("one on a network share", format!(r"\\{RELATIVE}.invalid\share{}", name("b"))),
            ("one on a network share with `/`", format!("//{RELATIVE}.invalid/share{}", name("b"))),
            ("a device", if folder { "NUL".into() } else { format!("NUL.{ext}") }),
        ];
        if self.links {
            forms.push(("a folder link", at(format!("{root}/away{}", name("b")))));
            forms.push(("a link that leads nowhere", self.at(&format!("{root}/dangling.{ext}"))));
            if !folder {
                forms.push(("a file link", self.at(&format!("{root}/leak.{ext}"))));
            }
        }
        if cfg!(windows) {
            forms.push(("a device in the root", self.at(&format!("{root}/NUL.{ext}"))));
            forms.push(("a stream of a file in the root", self.at(&format!("{root}/b.{ext}:stream.{ext}"))));
        }
        forms
    }
}

impl Default for Folders {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
fn link(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn link(target: &Path, link: &Path) -> bool {
    let made = if target.is_dir() { std::os::windows::fs::symlink_dir(target, link) } else { std::os::windows::fs::symlink_file(target, link) };
    made.is_ok()
}

#[cfg(not(any(unix, windows)))]
fn link(_: &Path, _: &Path) -> bool {
    false
}

/// Objects of the session a sweep runs the commands in.
#[derive(Clone, Copy, Debug)]
pub struct Objects {
    /// A closed path.
    pub shape: u64,
    /// An image linked to a file.
    pub linked: u64,
    /// An image kept in the document.
    pub embedded: u64,
}

/// A session with what commands ask for before they come to their path: a saved document with art,
/// presets, variables, a symbol, a library, a material, assets, a composite font, type whose font
/// is missing, a linked and an embedded image, and an image whose file is missing.
fn session(folders: &Folders) -> (Session, Objects) {
    let mut s = Fixture::Multi.session();
    let missing = folders.at("in/missing.png");
    std::fs::copy(folders.at("in/b.png"), &missing).expect("a copy");
    for (id, params) in [
        ("assets.add", json!({})),
        ("document.exportPresets.save", json!({"name": "P", "settings": {"formats": [{"format": "svg"}]}})),
        ("imageTrace.presets.save", json!({"name": "P"})),
        ("flattener.presets.save", json!({"name": "P"})),
        ("pdf.preset.save", json!({"name": "P"})),
        ("print.presets.save", json!({"name": "P"})),
        ("perspective.presets.save", json!({"name": "P"})),
        ("variable.define", json!({"name": "Title", "kind": "text"})),
        ("dataset.new", json!({"name": "Row", "values": {"Title": "One"}})),
        ("library.create", json!({"name": "Library"})),
        ("material.new", json!({"name": "Material"})),
        ("type.compositeFonts.set", json!({"fonts": [{"name": "Set", "parts": {"kanji": {"font": "Source Sans 3"}}}]})),
        ("type.mojikumiSets.set", json!({"sets": [{"name": "Editorial", "base": "none"}]})),
        ("text.create", json!({"x": 10, "y": 40, "text": "Ab", "font": "No Such Font Family"})),
        ("shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20})),
        ("symbol.new", json!({"name": "Symbol"})),
        ("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})),
        ("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})),
        ("assets.add3D", json!({})),
        ("file.place", json!({"path": missing, "link": true})),
    ] {
        exec(&mut s, id, params);
    }
    let mut add = |id: &str, params: Value| {
        exec(&mut s, id, params);
        s.doc().expect("a document").selection.objects[0].0
    };
    let picture = folders.at("in/b.png");
    let objects = Objects {
        linked: add("file.place", json!({"path": picture, "link": true})),
        embedded: add("file.place", json!({"path": picture, "link": false})),
        shape: add("shape.rectangle", json!({"x": 70, "y": 10, "width": 20, "height": 20})),
    };
    exec(&mut s, "document.save", json!({"path": folders.at("in/doc.vectorcraft")}));
    std::fs::remove_file(missing).expect("a file");
    (s, objects)
}

/// A session with two drawings of one font family, each with a glyph on an artboard.
fn drawings() -> (Session, Objects) {
    let mut s = Session::new();
    for style in ["regular", "bold"] {
        let mut doc = Document::new(600.0, 1000.0);
        doc.artboards[0].name = "A".into();
        let outline = Affine::translate((100.0, 100.0)) * Rect::new(0.0, 0.0, 300.0, 700.0).to_path(0.1);
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, node).expect("insert");
        s.add_document(doc, None);
        exec(&mut s, "document.setFontSettings", json!({"family": "Poster", "features": {"style": style}}));
    }
    (s, Objects { shape: 0, linked: 0, embedded: 0 })
}

/// Whether [`drawings`] is the session for command `id`, and not [`session`].
fn exports_a_font(id: &str) -> bool {
    id.starts_with("document.exportFont")
}

/// The extension of the files the param takes.
fn extension(param: PathParam) -> &'static str {
    match (param.id, param.key) {
        ("variable.import", _) => "csv",
        ("swatch.library.save", _) => "gpl",
        ("script.run" | "ui.runScript", _) => "js",
        ("file.info.applyTemplate", _) => "xmp",
        ("links.unembed", "path") => "png",
        // The command puts this extension in place of another one.
        ("file.saveAsTemplate", _) => "vctemplate",
        _ => "svg",
    }
}

/// The calls that give the path `p` to a param of an engine command that asks for more than the
/// path, or gives it below its own key. `None` for the other commands, which get the path alone.
fn calls(param: PathParam, p: &str, folders: &Folders, objects: Objects) -> Option<Vec<Value>> {
    let steps = json!([{"command": "select.all", "params": {}}]);
    let source = folders.at("in");
    let call = match (param.id, param.key) {
        ("prefs.set", key) => return Some(vec![json!({"key": key, "value": p}), json!({"values": {key: p}})]),
        (_, "settings.ppd.path") => json!({"settings": {"ppd": {"path": p}}}),
        ("document.compare", "diffPath") => json!({"path": folders.at("in/b.svg"), "diffPath": p}),
        ("document.importFontOutlines", _) => {
            return Some(vec![json!({"path": p, "characters": "A"}), json!({"sources": [{"path": p}], "characters": "A"})]);
        }
        ("document.exportFont", _) => json!({"format": "ttf", "path": p}),
        ("document.exportFontCollection", _) => json!({"format": "ttc", "path": p}),
        ("action.batch", "folder") => json!({"commands": steps, "folder": p}),
        ("action.batch", "destinationFolder") => json!({"commands": steps, "folder": source, "destination": "folder", "destinationFolder": p}),
        ("action.batch", "errorLogPath") => json!({"commands": steps, "folder": source, "errorLogPath": p}),
        ("file.info.applyTemplate", _) => json!({"path": p, "mode": "replace"}),
        ("material.setMap", _) => json!({"name": "Material", "role": "baseColor", "path": p}),
        ("material.export", _) => json!({"name": "Material", "path": p}),
        ("cut.export", _) => json!({"ids": [objects.shape], "path": p}),
        ("cut.exportPdfs", _) => json!({"folder": p, "name": "Panel"}),
        ("links.relink", "path") => json!({"ids": [objects.linked], "path": p}),
        ("links.relink", "folder") => json!({"ids": [objects.linked], "folder": p}),
        ("links.relink", "paths") => json!({"scope": "each", "paths": [{"ids": [objects.linked], "path": p}]}),
        ("links.unembed", "path") => json!({"id": objects.embedded, "path": p}),
        ("links.unembed", "folder") => json!({"ids": [objects.embedded], "folder": p}),
        ("addon.document.batchTraceFolder", "folder") => json!({"folder": p, "destinationFolder": folders.at("out")}),
        ("addon.document.batchTraceFolder", "destinationFolder") => json!({"folder": source, "destinationFolder": p}),
        _ => return None,
    };
    Some(vec![call])
}

/// The path `p` alone under `key`, in each shape a param holds one: as text, in a list, in a list
/// of objects, and in an object of paths by name.
fn alone(key: &str, p: &str) -> Vec<Value> {
    vec![json!({key: p}), json!({key: [p]}), json!({key: [{"path": p}]}), json!({key: {"b": p}})]
}

/// Whether the reply `reply` holds a refusal of the automation roots.
fn refuses(reply: &str) -> bool {
    reply.contains("automation path rejected")
}

/// Whether the reply `reply` is that of a command that takes only absolute paths, to a path that
/// is relative here.
fn wants_absolute(reply: &str, path: &str) -> bool {
    !Path::new(path).is_absolute() && reply.contains("must be an absolute folder path")
}

/// Runs the command with an id and params in a `T`.
pub type Run<'a, T> = dyn Fn(&mut T, &Folders, &str, &Value) -> Result<String, String> + 'a;

/// A sweep of the params `params`, which runs the commands in a `T` that holds a session.
pub struct Sweep<'a, T> {
    /// The params to check.
    pub params: Vec<PathParam>,
    /// Additional params the sweep expects to give no direct refusal, with a reason for each.
    /// The sweep reports a direct refusal or an entry that matches no path param.
    pub not_refused: &'a [(&'a str, &'a str, &'a str)],
    /// A `T` for a session, with the roots of the folders.
    pub start: &'a dyn Fn(Session, &Folders) -> T,
    /// The result or the error of a call of a command, run under the roots of the folders.
    pub run: &'a Run<'a, T>,
    /// The calls that give a path to a param of a command the engine doesn't have, for a command
    /// that asks for more than the path. Return at least one call and the same number for every
    /// path of that param.
    pub calls: &'a dyn Fn(PathParam, &str) -> Option<Vec<Value>>,
}

/// What a sweep runs the commands in, and the objects of its session.
struct State<T> {
    /// Holds the session.
    host: T,
    /// The session's objects.
    objects: Objects,
    /// Whether the session is that of [`drawings`].
    drawn: bool,
}

impl<T> Sweep<'_, T> {
    /// What is wrong, a line for each: a path out of the roots that a command does not refuse, a
    /// file that changed outside them, and an entry of the lists of left out params that is out of
    /// date.
    pub fn problems(&self) -> Vec<String> {
        let folders = Folders::new();
        let before = folders.outside();
        let mut states = [false, true].map(|drawn| self.state(&folders, drawn));
        let mut problems = vec![];
        for &param in &self.params {
            let state = &mut states[usize::from(exports_a_font(param.id))];
            problems.extend(self.check(param, &folders, state).into_iter().map(|why| format!("{} `{}` {why}", param.id, param.key)));
        }
        let listed = NOT_REFUSED.iter().chain(self.not_refused);
        let unknown = listed.filter(|(id, key, _)| !self.params.iter().any(|p| (p.id, p.key) == (*id, *key)));
        problems.extend(unknown.map(|(id, key, _)| format!("{id} `{key}` is left out and is no param that holds a path")));
        if folders.outside() != before {
            problems.push("a file outside the roots changed".to_string());
        }
        problems
    }

    /// The state to run commands in, with the session of [`drawings`] or that of [`session`].
    fn state(&self, folders: &Folders, drawn: bool) -> State<T> {
        let (session, objects) = if drawn { drawings() } else { session(folders) };
        State { host: (self.start)(session, folders), objects, drawn }
    }

    /// The reply to a call of command `id`. A call that succeeds may change the session, so the
    /// next one gets a new state.
    fn reply(&self, folders: &Folders, state: &mut State<T>, id: &str, call: &Value) -> String {
        match (self.run)(&mut state.host, folders, id, call) {
            Ok(reply) => {
                *state = self.state(folders, state.drawn);
                reply
            }
            Err(reply) => reply,
        }
    }

    /// What is wrong with `param`.
    fn check(&self, param: PathParam, folders: &Folders, state: &mut State<T>) -> Vec<String> {
        let objects = state.objects;
        let given = |p: &str| (self.calls)(param, p).or_else(|| calls(param, p, folders, objects));
        let ext = extension(param);
        let outside = &folders.forms("in", param.folder, ext)[0].1;
        let first = given(outside);
        let every = first.is_some();
        let first = first.unwrap_or_else(|| alone(param.key, outside));
        let count = first.len();
        assert!(count > 0, "{} `{}` must have at least one call", param.id, param.key);
        let mut replies: Vec<String> = vec![];
        for call in first {
            replies.push(self.reply(folders, state, param.id, &call));
            // The first shape of a path alone that comes to the check stands for the others.
            if !every && replies.last().is_some_and(|reply| refuses(reply)) {
                break;
            }
        }
        let taken: Vec<usize> = (0..replies.len()).filter(|i| refuses(&replies[*i])).collect();
        if NOT_REFUSED.iter().chain(self.not_refused).any(|(id, key, _)| (param.id, param.key) == (*id, *key)) {
            return taken.iter().map(|i| format!("is left out of the check, and refuses a path: {}", short(&replies[*i]))).collect();
        }
        let mut problems = vec![];
        if WRITTEN.contains(&(param.id, param.key)) {
            for &i in &taken {
                let reply = &replies[i];
                if !reply.contains("outside the write root") {
                    problems.push(format!("expected a refusal saying `outside the write root`: {}", short(reply)));
                }
            }
        } else if is_engine_command(param.id) {
            let written = taken.iter().map(|&i| &replies[i]).filter(|reply| reply.contains("outside the write root"));
            problems.extend(written.map(|reply| format!("names a write destination and is not in `WRITTEN`: {}", short(reply))));
        }
        if taken.is_empty() || every && taken.len() < replies.len() {
            problems.extend(replies.iter().filter(|reply| !refuses(reply)).map(|reply| format!("does not refuse a path: {}", short(reply))));
            return problems;
        }
        let root = if replies[taken[0]].contains("outside the write root") { "out" } else { "in" };
        let mut forms = folders.forms(root, param.folder, ext);
        if READ_AND_WRITTEN.contains(&(param.id, param.key)) {
            forms.extend([("the read root", folders.at("in")), ("the write root", folders.at("out"))]);
        }
        for (form, path) in forms.into_iter().skip(1) {
            let calls = given(&path);
            assert_eq!(calls.is_some(), every, "{} `{}` must provide calls for every path or none", param.id, param.key);
            let calls = calls.unwrap_or_else(|| alone(param.key, &path));
            assert_eq!(calls.len(), count, "{} `{}` must have the same number of calls for every path", param.id, param.key);
            for &i in &taken {
                let reply = self.reply(folders, state, param.id, &calls[i]);
                if !refuses(&reply) && !wants_absolute(&reply, &path) {
                    problems.push(format!("does not refuse {form}: {}", short(&reply)));
                }
            }
        }
        problems
    }
}

/// The start of `reply`, for a message.
fn short(reply: &str) -> String {
    reply.chars().take(300).collect()
}
