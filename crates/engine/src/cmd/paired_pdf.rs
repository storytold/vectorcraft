//! `cut.exportPdfs` writes two PDFs of the same artboards from one document revision: the artwork to
//! print and the lines to cut, both with the same registration marks.
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind, coverage};

use super::addons::{Role, RoleTable};
use super::links::LinkBase;
use super::{CommandSpec, Result, Session, bad, cmd, cutjob, fileio, given, has_doc, text_param};
use crate::EngineError;

pub const CMD: &str = "cut.exportPdfs";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "cut.exportPdfs",
        "Export Print and Cut PDFs…",
        ["Object", "Cutting"],
        None,
        "{folder: absolute path of an existing folder, name: job name, cut?: top-level layer id (default: the only layer of nothing but Cut and fold lines that has Cut lines, or when no layer has Cut lines the only one of nothing but fold lines), marks?: top-level layer id or null for none (default: the layer cut.marks made), printSuffix?: \"_print\", cutSuffix?: \"_cut\"} write <name><printSuffix>.pdf, the visible printing layers and the marks with the cut layer hidden and set not to print, and <name><cutSuffix>.pdf, only the cut layer and the marks. Both have every artboard and no editing data. A role counts only on a visible top stroke with positive width and opacity. Objects with cut or fold lines in other layers are in neither file, including their fills, and a warning names each layer. Export fails if a printing artwork layer has a live object that mixes role lines with other artwork. Put them in separate objects. An error when several layers fit and none is given, and when either file exists: neither is written then → {print, cut, warnings}",
        has_doc,
        export
    )]
}

/// The top-level layers of a document that can be the cut layer or the registration layer without
/// being named. Template layers, which no file has, are left out.
#[derive(Default)]
pub struct Candidates {
    /// The layers with a line of the Cut role.
    pub cut: Vec<u64>,
    /// The layers whose lines all have another role: Crease, Partial Cut or Perforation.
    pub folds: Vec<u64>,
    /// The layers in `cut` and `folds` that hold nothing else, and the layers that hold nothing.
    only_lines: Vec<u64>,
    /// The layers `cut.marks` made.
    pub marks: Vec<u64>,
}

impl Candidates {
    /// The layers the cut layer is suggested from: those with Cut lines, or without any those with
    /// other lines. A layer that also holds artwork, which the print file would lose, is not suggested.
    pub fn suggested_cut(&self) -> Vec<u64> {
        let from = if self.cut.is_empty() { &self.folds } else { &self.cut };
        from.iter().copied().filter(|id| self.only_lines.contains(id)).collect()
    }

    /// Whether layer `id` has a line of any role.
    pub fn has_lines(&self, id: u64) -> bool {
        self.cut.contains(&id) || self.folds.contains(&id)
    }
}

/// Whether `n` is a layer that a file can have: any but a template.
pub fn can_export(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { template: false, .. })
}

/// The [`Candidates`] of `d`, by the swatches its role table names now.
pub fn candidates(d: &Document) -> Candidates {
    let roles = RoleTable::of(d);
    let mut found = Candidates::default();
    for layer in d.layers.iter().filter(|l| can_export(l)) {
        let id = layer.id.0;
        if cutjob::marks_value(layer).is_some() {
            found.marks.push(id);
            continue;
        }
        let mut contents = Contents::default();
        for object in output_objects(layer) {
            let part = object.contents(&roles);
            contents.add(part.role, part.artwork);
        }
        if contents.role == Some(Role::Cut) {
            found.cut.push(id);
        } else if contents.role.is_some() {
            found.folds.push(id);
        }
        if !contents.artwork {
            found.only_lines.push(id);
        }
    }
    found
}

/// What a layer or an object draws.
#[derive(Default)]
struct Contents {
    /// The role of its lines: Cut when one of them has it, else that of any other line.
    role: Option<Role>,
    /// Whether it draws anything that is not a line with a role.
    artwork: bool,
}

impl Contents {
    fn add(&mut self, role: Option<Role>, artwork: bool) {
        if self.role != Some(Role::Cut) {
            self.role = role.or(self.role);
        }
        self.artwork |= artwork;
    }
}

/// An object that output draws.
struct OutputObject<'a> {
    node: &'a Node,
    /// Whether it is the clipping path of its group or layer, which can't have a role.
    clipping: bool,
}

impl OutputObject<'_> {
    /// The object's own role, when the stroke that gives it draws.
    fn role(&self, roles: &RoleTable) -> Option<Role> {
        if self.clipping || !self.node.appearance.stroke().is_some_and(|s| s.visible && s.width > 0.0 && s.opacity > 0.0) {
            return None;
        }
        roles.role_of(self.node)
    }

    /// What the object draws: for a live object ([`is_live`]), what its members draw.
    fn contents(&self, roles: &RoleTable) -> Contents {
        if self.clipping || !is_live(self.node) {
            let role = self.role(roles);
            return Contents { role, artwork: role.is_none() };
        }
        let mut contents = Contents::default();
        for member in collect_output(self.node, true) {
            let role = member.role(roles);
            contents.add(role, role.is_none() && (member.clipping || draws_artwork(member.node)));
        }
        contents
    }
}

/// Whether `n` draws art made from its members.
fn is_live(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. })
}

/// Whether `n` paints anything. Only paths and compound paths can be without paint.
fn draws_artwork(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return true;
    }
    n.appearance.has_crop_marks()
        || n.appearance.effects.iter().any(|effect| effect.paints_without_input())
        || n.appearance.items.iter().any(|item| {
            item.visible()
                && item.opacity() > 0.0
                && (item.paints_without_input()
                    || (coverage::draws_color(item.paint()) && !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0)))
        })
}

/// Whether a sublayer prints. True for anything else.
fn sublayer_prints(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { template: true, .. } | NodeKind::Layer { printable: false, .. })
}

/// The objects that `layer` puts on a page once it is visible and prints, those of its sublayers and
/// groups included. A group keeps its bounds when its members are hidden, so its members are listed.
fn output_objects(layer: &Node) -> Vec<OutputObject<'_>> {
    collect_output(layer, false)
}

/// The members of `n` that output draws. A blend draws its hidden members too.
fn drawn_members(n: &Node) -> Vec<&Arc<Node>> {
    if matches!(n.kind, NodeKind::Blend { .. }) {
        return n.children().into_iter().flatten().collect();
    }
    n.drawn_children().filter(|c| sublayer_prints(c)).collect()
}

/// The objects that `root` draws, a clipping path when it has paint of its own. With `expand_live`,
/// the members of live objects ([`is_live`]) are listed in their place.
fn collect_output(root: &Node, expand_live: bool) -> Vec<OutputObject<'_>> {
    let mut out = vec![];
    let mut stack = vec![OutputObject { node: root, clipping: root.is_clipping_path() }];
    while let Some(object) = stack.pop() {
        let node = object.node;
        if node.is_guide() || node.opacity <= 0.0 {
            continue;
        }
        if object.clipping {
            let paint = node.clip_paint();
            if [paint.background, paint.fill, paint.stroke].into_iter().flatten().any(|part| draws_artwork(&part)) {
                out.push(object);
            }
        } else if matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) || (expand_live && is_live(node)) {
            let clip = node.clipping_path();
            stack.extend(
                drawn_members(node)
                    .into_iter()
                    .map(|c| OutputObject { node: c, clipping: c.is_clipping_path() || clip.is_some_and(|mask| Arc::ptr_eq(mask, c)) }),
            );
        } else if node.geometric_bounds().is_some() {
            out.push(object);
        }
    }
    out
}

/// The outermost sublayers of `layer` that are hidden, templates or do not print.
fn unprinted_sublayers(layer: &Node) -> Vec<NodeId> {
    let mut out = vec![];
    let mut stack = vec![layer];
    while let Some(node) = stack.pop() {
        for sublayer in node.children().into_iter().flatten().filter(|c| c.is_layer()) {
            if sublayer.visible && sublayer_prints(sublayer) {
                stack.push(sublayer);
            } else {
                out.push(sublayer.id);
            }
        }
    }
    out
}

/// The layer `value` names, or with none the only one of `ids`. `what` names the layer in errors.
fn choose(d: &Document, value: Option<&Value>, what: &str, ids: &[u64]) -> Result<NodeId> {
    let id = match (value, ids) {
        (Some(value), _) => value.as_u64().ok_or_else(|| bad(CMD, format!("`{what}` must be a layer id")))?,
        (None, [only]) => *only,
        (None, []) => return Err(bad(CMD, format!("no layer is known as the {what} layer: give its id in `{what}`"))),
        (None, _) => return Err(bad(CMD, format!("several layers can be the {what} layer: give the id of one in `{what}`"))),
    };
    let layer = d.layers.iter().find(|l| l.id.0 == id && can_export(l));
    layer.map(|l| l.id).ok_or_else(|| bad(CMD, format!("`{what}` must be a top-level layer that is not a template")))
}

/// The layers of `d` that a job uses besides the artwork.
struct Picked {
    cut: NodeId,
    marks: Option<NodeId>,
}

impl Picked {
    fn of(d: &Document, p: &Value, found: &Candidates) -> Result<Self> {
        if cutjob::has_nested_marks(d) {
            return Err(bad(CMD, cutjob::NESTED_MARKS));
        }
        let cut = choose(d, given(p, "cut"), "cut", &found.suggested_cut())?;
        let marks = match p.get("marks") {
            Some(Value::Null) => None,
            None if found.marks.is_empty() => None,
            value => Some(choose(d, value, "marks", &found.marks)?),
        };
        if marks == Some(cut) || found.marks.contains(&cut.0) || marks.is_some_and(|id| found.has_lines(id.0)) {
            return Err(bad(CMD, "`cut` and `marks` must be separate layers: one with the lines to cut, one with the registration marks"));
        }
        let picked = Self { cut, marks };
        if d.layers.iter().any(|l| picked.has(l) && output_objects(l).is_empty()) {
            return Err(bad(CMD, "the cut layer and the registration layer must each hold visible objects"));
        }
        Ok(picked)
    }

    fn has(&self, layer: &Node) -> bool {
        layer.id == self.cut || Some(layer.id) == self.marks
    }

    /// The document of the print file: the layers of `source` that print, without any cut or fold line,
    /// the marks, and the cut layer hidden and set not to print. An error when nothing but marks prints.
    fn print(&self, source: &Document, found: &Candidates) -> Result<Document> {
        let mut d = source.clone();
        let prints = |l: &Node| l.visible && can_export(l) && matches!(l.kind, NodeKind::Layer { printable: true, .. });
        d.layers.retain(|l| self.has(l) || (prints(l) && !found.marks.contains(&l.id.0)));
        d.drop_lookup_cache();
        let artwork = || d.layers.iter().filter(|l| !self.has(l));
        // A PDF with layers keeps the ones that do not show or print, so those sublayers are taken out.
        let sublayers: Vec<NodeId> = artwork().flat_map(|l| unprinted_sublayers(l)).collect();
        let lines = omitted_lines(artwork().map(Arc::as_ref), &RoleTable::of(source))?;
        d.remove_many(&sublayers)?;
        for id in lines {
            if let Some(line) = d.node_mut(id) {
                line.visible = false;
            }
        }
        if !d.layers.iter().any(|l| !self.has(l) && !output_objects(l).is_empty()) {
            return Err(bad(CMD, "there is no artwork to print: put it on a visible layer that prints, apart from the cut lines and the marks"));
        }
        self.show(&mut d, false);
        Ok(d)
    }

    /// The document of the cut file: the cut layer and the marks of `source`.
    fn cut(&self, source: &Document) -> Document {
        let mut d = source.clone();
        d.layers.retain(|l| self.has(l));
        self.show(&mut d, true);
        d
    }

    /// Makes the marks layer of `d` visible and printing, and the cut layer too when `cut` is set, else
    /// neither.
    fn show(&self, d: &mut Document, cut: bool) {
        for layer in d.layers.iter_mut().filter(|l| self.has(l)) {
            let layer = Arc::make_mut(layer);
            let shown = cut || layer.id != self.cut;
            layer.visible = shown;
            if let NodeKind::Layer { printable, .. } = &mut layer.kind {
                *printable = shown;
            }
        }
        d.drop_lookup_cache();
    }

    /// A warning for each layer of `d` whose lines or marks are in neither file.
    fn left_out(&self, d: &Document, found: &Candidates) -> Vec<String> {
        let left = d.layers.iter().filter(|l| !self.has(l)).filter_map(|l| {
            let what = if found.has_lines(l.id.0) {
                "objects with cut or fold lines"
            } else if self.marks.is_some() && found.marks.contains(&l.id.0) {
                "registration marks"
            } else {
                return None;
            };
            Some(format!("The {what} on layer \"{}\" (id {}) are in neither file", l.name.as_deref().unwrap_or("Layer"), l.id.0))
        });
        left.collect()
    }
}

/// The objects of the layers `artwork` that draw lines with a role, which the print file leaves out. An
/// error when one of them is made from artwork too.
fn omitted_lines<'a>(artwork: impl Iterator<Item = &'a Node>, roles: &RoleTable) -> Result<Vec<NodeId>> {
    let mut lines = vec![];
    for layer in artwork {
        for object in output_objects(layer) {
            let contents = object.contents(roles);
            if contents.role.is_none() {
                continue;
            }
            if contents.artwork {
                let name = layer.name.as_deref().unwrap_or("Layer");
                let id = object.node.id.0;
                return Err(bad(
                    CMD,
                    format!(
                        "Object {id} on layer {name:?} contains both cut or fold lines and artwork. Put them in separate objects before exporting."
                    ),
                ));
            }
            lines.push(object.node.id);
        }
    }
    Ok(lines)
}

/// The paths of the print file and the cut file `p` names, neither of which exists.
fn paths(p: &Value) -> Result<(String, String)> {
    let folder = text_param(p, "folder", CMD)?.filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(CMD, "missing `folder`"))?;
    let folder = Path::new(folder);
    if !folder.is_absolute() {
        return Err(bad(CMD, "`folder` must be an absolute path"));
    }
    let name = text_param(p, "name", CMD)?.unwrap_or_default().trim();
    let name = name.strip_suffix(".pdf").unwrap_or(name);
    let print = text_param(p, "printSuffix", CMD)?.unwrap_or("_print");
    let cut = text_param(p, "cutSuffix", CMD)?.unwrap_or("_cut");
    if [name, print, cut].iter().any(|part| part.trim().is_empty()) {
        return Err(bad(CMD, "`name`, `printSuffix` and `cutSuffix` must not be empty"));
    }
    if print.to_lowercase() == cut.to_lowercase() {
        return Err(bad(CMD, "`printSuffix` and `cutSuffix` must differ in more than case"));
    }
    let path = |suffix: &str| -> Result<String> {
        let file = format!("{name}{suffix}.pdf");
        if file.chars().any(char::is_control) || fileio::safe_file_name(&file) != file {
            return Err(bad(CMD, format!("{file:?} can't be a file name on every system: leave out / \\ : * ? \" < > | and device names")));
        }
        let target = folder.join(file);
        let path = target.to_str().ok_or_else(|| bad(CMD, "`folder` must be Unicode text"))?;
        #[cfg(not(target_arch = "wasm32"))]
        fileio::may_write(path)?;
        if target.try_exists().map_err(|e| EngineError::Other(format!("{path}: {e}")))? {
            return Err(EngineError::Other(format!("{path} already exists: choose another name, suffix or folder")));
        }
        Ok(path.to_string())
    };
    Ok((path(print)?, path(cut)?))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(bad(CMD, "the web app can't write files into a folder"));
    }
    let st = s.doc()?;
    let (print, cut) = paths(p)?;
    let source: Cow<'_, Document> = st.doc.without_edit_modes();
    let found = candidates(&source);
    let picked = Picked::of(&source, p, &found)?;
    let encode = |d: &Document, layers: bool| {
        let settings = json!({"compatibility": "1.6", "createLayers": layers, "preserveEditing": false, "includeNonPrinting": false});
        fileio::check_linked_scripts(CMD, "pdf", st, &settings)?;
        fileio::check_linked_images(CMD, "pdf", st, d, &settings)?;
        fileio::pdf::encode_with_base(CMD, d, &settings, LinkBase::of(st))
    };
    // Both are encoded before either is written.
    let (print_bytes, mut notes) = encode(&picked.print(&source, &found)?, true)?;
    let (cut_bytes, cut_notes) = encode(&picked.cut(&source), false)?;
    notes.extend(cut_notes);
    let mut warnings = picked.left_out(&source, &found);
    for text in fileio::note_texts(&notes) {
        if !warnings.contains(&text) {
            warnings.push(text);
        }
    }
    fileio::write_new_file(&print, &print_bytes)?;
    if let Err(e) = fileio::write_new_file(&cut, &cut_bytes) {
        return Err(EngineError::Other(format!("the print PDF was saved as {print}, but the cut PDF was not: {e}")));
    }
    Ok(json!({"print": print, "cut": cut, "warnings": warnings}))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    use vectorcraft_testkit::TempDir;

    /// A layer named `name` with one rectangle at `x` that carries `role`; its id.
    fn add_lines(s: &mut Session, name: &str, role: &str, x: f64) -> Value {
        let layer = s.execute("layer.new", &json!({"name": name, "top": true})).unwrap()["id"].clone();
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 200, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": role})).unwrap();
        layer
    }

    /// Artwork at x 120 on the first layer.
    fn artwork() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 120, "y": 100, "width": 60, "height": 30})).unwrap();
        s
    }

    /// [`artwork`], cut lines at x 320 on the layer Knife, and registration marks.
    fn job() -> Session {
        let mut s = artwork();
        add_lines(&mut s, "Knife", "cut", 320.0);
        s.execute("cut.marks", &json!({})).unwrap();
        s
    }

    /// Exports `s` to `dir` as Panel with `more` params → the reply and the two files.
    fn pair(s: &mut Session, dir: &TempDir, more: Value) -> (Value, Vec<u8>, Vec<u8>) {
        let mut p = json!({"folder": dir.to_string_lossy(), "name": "Panel"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        let reply = s.execute(CMD, &p).unwrap();
        let read = |key: &str| std::fs::read(reply[key].as_str().unwrap()).unwrap();
        let (print, cut) = (read("print"), read("cut"));
        (reply, print, cut)
    }

    /// The error of a job that must fail, which leaves no file in the folder.
    fn refused(s: &mut Session, more: Value) -> String {
        let dir = TempDir::new("paired-refused");
        let mut p = json!({"folder": dir.to_string_lossy(), "name": "Panel"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        let e = s.execute(CMD, &p).unwrap_err().to_string();
        assert_eq!(std::fs::read_dir(dir.as_path()).unwrap().count(), 0, "{e}");
        e
    }

    /// The boxes of the paths of `doc`, on its visible layers only with `visible`.
    fn boxes(mut doc: Document, visible: bool) -> Vec<craft_geom::Rect> {
        doc.layers.retain(|l| l.visible || !visible);
        let mut out = vec![];
        doc.walk(|n| {
            if !n.is_clipping_path()
                && let NodeKind::Path { path, .. } = &n.kind
            {
                out.extend(path.bounds());
            }
        });
        out
    }

    /// Whether a path that shows in the PDF starts at `x`.
    fn shows(pdf: &[u8], x: f64) -> bool {
        starts_at(&boxes(vectorcraft_pdf::import(pdf).unwrap(), true), x)
    }

    fn starts_at(boxes: &[craft_geom::Rect], x: f64) -> bool {
        boxes.iter().any(|r| (r.x0 - x).abs() < 0.01)
    }

    #[test]
    fn both_files_have_the_same_pages_and_marks_and_only_the_print_file_hides_the_cut_lines() {
        let mut s = job();
        let original = Arc::clone(&s.doc().unwrap().doc);
        let dir = TempDir::new("paired-pdf");
        let (reply, print, cut) = pair(&mut s, &dir, json!({}));
        assert_eq!(reply["print"].as_str(), dir.join("Panel_print.pdf").to_str());
        assert_eq!(reply["cut"].as_str(), dir.join("Panel_cut.pdf").to_str());
        assert!(Arc::ptr_eq(&original, &s.doc().unwrap().doc), "the document did not change");
        assert_eq!(s.journal.last().map(|(id, _)| id.as_str()), Some(CMD), "an action can record the export");
        let page = |bytes: &[u8]| vectorcraft_pdf::info(bytes, None).unwrap().pages[0].boxes.clone();
        assert!(!page(&print).is_empty());
        assert_eq!(page(&print), page(&cut));
        for file in [&print, &cut] {
            assert!(!String::from_utf8_lossy(file).contains("/EmbeddedFiles"), "no editing data");
        }
        let reopened = vectorcraft_pdf::import(&print).unwrap();
        let knife = reopened.layers.iter().find(|l| l.name.as_deref() == Some("Knife")).unwrap();
        assert!(!knife.visible);
        assert!(matches!(knife.kind, NodeKind::Layer { printable: false, .. }));
        assert!(starts_at(&boxes(reopened, false), 320.0), "the lines are in the hidden layer");
        assert!(shows(&print, 120.0) && !shows(&print, 320.0));
        // Every path of the cut file, hidden ones too.
        let lines = boxes(vectorcraft_pdf::import(&cut).unwrap(), false);
        assert!(starts_at(&lines, 320.0) && !starts_at(&lines, 120.0), "{lines:?}");
        let marks = |v: Vec<craft_geom::Rect>| v.into_iter().filter(|r| r.x1 < 100.0 || r.x0 > 700.0).collect::<Vec<_>>();
        let printed = marks(boxes(vectorcraft_pdf::import(&print).unwrap(), true));
        assert!(printed.len() >= 3, "{printed:?}");
        assert_eq!(printed, marks(lines));
    }

    #[test]
    fn a_name_that_is_taken_or_not_portable_leaves_no_file() {
        let mut s = job();
        let dir = TempDir::new("paired-collision");
        let taken = dir.join("Panel_corte.pdf");
        std::fs::write(&taken, b"previous").unwrap();
        s.execute(CMD, &json!({"folder": dir.to_string_lossy(), "name": "Panel", "cutSuffix": "_corte"})).unwrap_err();
        assert!(!dir.join("Panel_print.pdf").exists());
        assert_eq!(std::fs::read(taken).unwrap(), b"previous");
        for more in [
            json!({"cutSuffix": "_PRINT"}),
            json!({"cutSuffix": "/other"}),
            json!({"cutSuffix": " "}),
            json!({"name": ""}),
            json!({"name": "CON", "printSuffix": ".a"}),
        ] {
            refused(&mut s, more);
        }
    }

    #[test]
    fn lines_of_a_layer_that_is_not_the_cut_layer_are_in_neither_file_with_a_warning() {
        let mut s = job();
        let other = add_lines(&mut s, "Second Knife", "cut", 520.0);
        refused(&mut s, json!({}));
        let cut = candidates(&s.doc().unwrap().doc).cut[0];
        assert_ne!(json!(cut), other);
        let dir = TempDir::new("paired-choice");
        let (reply, print, cut) = pair(&mut s, &dir, json!({"cut": cut, "printSuffix": "-art", "cutSuffix": "_corte"}));
        assert_eq!(reply["print"].as_str(), dir.join("Panel-art.pdf").to_str());
        for (file, x) in [(&print, 320.0), (&print, 520.0), (&cut, 520.0)] {
            assert!(!shows(file, x), "{x}");
        }
        assert!(shows(&cut, 320.0));
        let warnings = reply["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("objects with cut or fold lines on layer \"Second Knife\"")), "{warnings:?}");
    }

    #[test]
    fn a_fold_line_does_not_print_and_the_artwork_on_its_layer_does() {
        let mut s = artwork();
        let line = s.execute("shape.rectangle", &json!({"x": 420, "y": 200, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "crease"})).unwrap();
        // Lines on a sublayer that does not print are not in the PDF as a layer that can be shown.
        let art = s.doc().unwrap().doc.layers[0].id.0;
        s.execute("layer.newSublayer", &json!({"parent": art, "name": "Old Lines", "printable": false})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 520, "y": 200, "width": 72, "height": 40})).unwrap();
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-fold");
        let (_, print, cut) = pair(&mut s, &dir, json!({}));
        assert!(!starts_at(&boxes(vectorcraft_pdf::import(&print).unwrap(), false), 520.0));
        assert!(shows(&print, 120.0) && !shows(&print, 420.0) && !shows(&print, 320.0));
        assert!(shows(&cut, 320.0) && !shows(&cut, 420.0));
    }

    #[test]
    fn a_blend_of_cut_lines_does_not_print() {
        let mut s = artwork();
        let line = |s: &mut Session, y: f64| {
            let id = s.execute("shape.rectangle", &json!({"x": 420, "y": y, "width": 72, "height": 20})).unwrap()["id"].clone();
            s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": "cut"})).unwrap();
            id
        };
        let ends = [line(&mut s, 200.0), line(&mut s, 400.0)];
        s.execute("select.set", &json!({"ids": ends})).unwrap();
        s.execute("object.blend.make", &json!({})).unwrap();
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-blend");
        let (_, print, _) = pair(&mut s, &dir, json!({}));
        assert!(shows(&print, 120.0) && !shows(&print, 420.0));
    }

    #[test]
    fn a_blend_of_lines_and_artwork_must_be_separated() {
        let mut s = artwork();
        let mixed = add_lines(&mut s, "Mixed", "cut", 420.0).as_u64().unwrap();
        let line = s.doc().unwrap().doc.node(NodeId(mixed)).unwrap().children().unwrap()[0].id.0;
        let art = s.execute("shape.rectangle", &json!({"x": 420, "y": 400, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("object.blend.make", &json!({"ids": [line, art]})).unwrap();
        let knife = add_lines(&mut s, "Knife", "cut", 320.0).as_u64().unwrap();
        let found = candidates(&s.doc().unwrap().doc);
        assert!(found.has_lines(mixed));
        assert_eq!(found.suggested_cut(), vec![knife]);
        let error = refused(&mut s, json!({}));
        assert!(error.contains("Mixed") && error.contains("separate objects"), "{error}");
    }

    #[test]
    fn a_fill_prints_when_its_role_stroke_does_not_draw() {
        let mut s = artwork();
        let layer = s.execute("layer.new", &json!({"name": "Fills", "top": true})).unwrap()["id"].as_u64().unwrap();
        for (x, visible, width, opacity) in [(420, false, 1.0, 1.0), (520, true, 0.0, 1.0), (620, true, 1.0, 0.0)] {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 200, "width": 72, "height": 40})).unwrap()["id"].as_u64().unwrap();
            s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": "cut"})).unwrap();
            s.edit("Turn off role stroke", |d, _| {
                let n = d.node_mut(NodeId(id)).unwrap();
                n.appearance.set_fill(Paint::solid(Color::BLACK));
                let stroke = n.appearance.stroke_mut().unwrap();
                (stroke.visible, stroke.width, stroke.opacity) = (visible, width, opacity);
                Ok(())
            })
            .unwrap();
        }
        assert!(!candidates(&s.doc().unwrap().doc).has_lines(layer));
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-role-stroke");
        let (_, print, _) = pair(&mut s, &dir, json!({}));
        assert!([420.0, 520.0, 620.0].into_iter().all(|x| shows(&print, x)));
    }

    #[test]
    fn a_painted_clipping_path_counts_as_artwork() {
        let mut s = artwork();
        let art = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        let mask = s.execute("shape.rectangle", &json!({"x": 110, "y": 90, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [art.0, mask]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.edit("Hide clipped art", |d, _| {
            d.node_mut(art).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        add_lines(&mut s, "Knife", "cut", 320.0);
        assert!(refused(&mut s, json!({})).contains("no artwork to print"));

        let black = Paint::solid(Color::BLACK);
        for appearance in [Appearance::basic(black.clone(), Paint::None, 0.0), Appearance::basic(Paint::None, black, 1.0)] {
            s.edit("Paint clipping path", |d, _| {
                d.node_mut(NodeId(mask)).unwrap().appearance = appearance.into();
                Ok(())
            })
            .unwrap();
            let dir = TempDir::new("paired-painted-clip");
            pair(&mut s, &dir, json!({}));
        }
    }

    #[test]
    fn a_layer_of_partial_cuts_is_the_cut_layer_when_no_layer_has_cut_lines() {
        let mut s = artwork();
        // A layer that holds artwork beside a fold line is not taken for it.
        add_lines(&mut s, "Box", "crease", 520.0);
        s.execute("shape.rectangle", &json!({"x": 620, "y": 100, "width": 60, "height": 30})).unwrap();
        assert!(candidates(&s.doc().unwrap().doc).suggested_cut().is_empty());
        refused(&mut s, json!({}));
        add_lines(&mut s, "Kiss Cut", "partialCut", 320.0);
        let dir = TempDir::new("paired-partial");
        let (reply, print, cut) = pair(&mut s, &dir, json!({}));
        assert!(shows(&cut, 320.0) && !shows(&print, 320.0), "{reply}");
    }

    #[test]
    fn lines_with_nothing_to_show_and_layers_with_nothing_to_print_are_refused() {
        // All the lines are on a sublayer that does not print.
        let mut s = artwork();
        let layer = s.execute("layer.new", &json!({"name": "Knife"})).unwrap()["id"].clone();
        s.execute("layer.newSublayer", &json!({"parent": layer, "name": "Off", "printable": false})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 320, "y": 200, "width": 72, "height": 40})).unwrap();
        refused(&mut s, json!({"cut": layer}));
        // The artwork shares the layer of the cut lines.
        let mut s = artwork();
        let line = s.execute("shape.rectangle", &json!({"x": 320, "y": 200, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
        refused(&mut s, json!({}));
    }

    #[test]
    fn marks_inside_another_layer_are_refused_and_a_template_is_no_candidate() {
        let mut s = job();
        let found = candidates(&s.doc().unwrap().doc);
        let marks = NodeId(found.marks[0]);
        s.execute("layer.setProps", &json!({"ids": [found.cut[0]], "template": true})).unwrap();
        assert!(candidates(&s.doc().unwrap().doc).cut.is_empty());
        refused(&mut s, json!({"cut": found.cut[0]}));
        s.execute("layer.setProps", &json!({"ids": [found.cut[0]], "template": false})).unwrap();
        s.edit("Nest", |d, _| {
            let layer = d.remove_many(&[marks])?;
            d.node_mut(NodeId(found.cut[0])).and_then(Node::children_mut).unwrap().extend(layer);
            d.drop_lookup_cache();
            Ok(())
        })
        .unwrap();
        assert!(refused(&mut s, json!({})).contains(cutjob::NESTED_MARKS));
    }
}
