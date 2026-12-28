//! Export the same artboards twice, sharing only the selected registration layer.
use super::{
    CommandSpec, Result, Session,
    addons::{Role, RoleTable},
    bad, cmd, cutjob, fileio, has_doc, text_param,
};
use crate::EngineError;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

pub const CMD: &str = "cut.exportPdfs";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "cut.exportPdfs",
        "Export Print and Cut PDFs…",
        ["Object", "Cutting"],
        None,
        "{folder: absolute directory, name: job name, cut?: top-level layer id, marks?: top-level layer id or null for none, printSuffix?: _print, cutSuffix?: _cut} export all artboards without editing data or replacement. Choose a layer if multiple layers carry the Cut role or registration metadata. Other candidates are excluded from both files. → {print, cut, warnings}",
        has_doc,
        export
    )]
}

/// Top-level layer ids proposed to both the dialog and automation. Follow
/// the document's current role table even after a spot swatch is renamed.
#[derive(Default)]
pub struct Candidates {
    pub cut: Vec<u64>,
    pub marks: Vec<u64>,
}

pub fn candidates(d: &Document) -> Candidates {
    let roles = RoleTable::of(d);
    let mut found = Candidates::default();
    for layer in &d.layers {
        if cutjob::marks_value(layer).is_some() {
            found.marks.push(layer.id.0);
            continue;
        }
        let mut stack = vec![layer.as_ref()];
        while let Some(node) = stack.pop() {
            if roles.role_of(node) == Some(Role::Cut) {
                found.cut.push(layer.id.0);
                break;
            }
            if let Some(children) = node.children() {
                stack.extend(children.iter().map(Arc::as_ref));
            }
        }
    }
    found
}

fn choose(d: &Document, p: &Value, key: &str, ids: &[u64]) -> Result<Option<NodeId>> {
    let id = match p.get(key) {
        Some(Value::Null) if key == "marks" => return Ok(None),
        Some(value) => value.as_u64().ok_or_else(|| bad(CMD, format!("Invalid {key} layer id.")))?,
        None => match ids {
            [] if key == "marks" => return Ok(None),
            [only] => *only,
            _ => return Err(bad(CMD, format!("Choose the {key} layer."))),
        },
    };
    d.layers
        .iter()
        .find(|l| l.id.0 == id && matches!(l.kind, NodeKind::Layer { template: false, .. }))
        .map(|l| Some(l.id))
        .ok_or_else(|| bad(CMD, format!("Choose a top-level, non-template {key} layer.")))
}

fn validate_part(value: &str) -> Result<&str> {
    if value.trim().is_empty() || value.len() > 1024 || value.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c)) {
        return Err(bad(CMD, "Use a nonempty job name and suffixes without path separators or reserved characters."));
    }
    Ok(value)
}

// A group keeps editing bounds even when its members are hidden. The selected
// top-level layer itself will be shown on the output copy, unlike its members.
fn has_output_art(layer: &Node) -> bool {
    let mut stack = vec![layer];
    while let Some(node) = stack.pop() {
        if node.is_guide() || node.is_clipping_path() || node.opacity == 0.0 {
            continue;
        }
        if matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
            stack.extend(node.drawn_children().map(Arc::as_ref));
        } else if node.geometric_bounds().is_some() {
            return true;
        }
    }
    false
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(bad(CMD, "Saving a PDF pair to a folder requires the desktop application."));
    }
    let st = s.doc()?;
    let folder = text_param(p, "folder", CMD)?.filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(CMD, "Choose an output folder."))?;
    let folder = Path::new(folder);
    if !folder.is_absolute() {
        return Err(bad(CMD, "Choose an absolute output folder."));
    }
    let raw = text_param(p, "name", CMD)?.unwrap_or_default().trim();
    let name = validate_part(raw.strip_suffix(".pdf").unwrap_or(raw))?;
    let print_suffix = validate_part(text_param(p, "printSuffix", CMD)?.unwrap_or("_print"))?;
    let cut_suffix = validate_part(text_param(p, "cutSuffix", CMD)?.unwrap_or("_cut"))?;
    if print_suffix.to_lowercase() == cut_suffix.to_lowercase() {
        return Err(bad(CMD, "Choose different print and cut suffixes."));
    }
    let path = |suffix: &str| -> Result<String> {
        let target = folder.join(format!("{name}{suffix}.pdf"));
        let path = target.to_str().ok_or_else(|| bad(CMD, "Invalid output path."))?;
        #[cfg(not(target_arch = "wasm32"))]
        fileio::may_write(path)?;
        if target.try_exists().map_err(|e| bad(CMD, e.to_string()))? {
            return Err(bad(CMD, format!("{} already exists. Choose another name.", target.display())));
        }
        Ok(path.to_string())
    };
    let print = path(print_suffix)?;
    let cut = path(cut_suffix)?;
    let source = st.doc.without_edit_modes();
    let found = candidates(&source);
    let contour = choose(&source, p, "cut", &found.cut)?.ok_or_else(|| bad(CMD, "Choose the cut layer."))?;
    let marks = choose(&source, p, "marks", &found.marks)?;
    if found.marks.contains(&contour.0) || marks.is_some_and(|id| found.cut.contains(&id.0)) {
        return Err(bad(CMD, "A registration layer cannot be used for cutting or a Cut layer for registration."));
    }
    let artwork = |n: &Node| n.id != contour && marks != Some(n.id) && !found.cut.contains(&n.id.0) && !found.marks.contains(&n.id.0);
    if marks == Some(contour) {
        return Err(bad(CMD, "Choose separate marks and cut layers."));
    }
    let selected = |n: &Node| n.id == contour || Some(n.id) == marks;
    if source.layers.iter().any(|n| selected(n) && !has_output_art(n)) {
        return Err(bad(CMD, "Show artwork inside each selected layer before exporting."));
    }
    if !source
        .layers
        .iter()
        .any(|n| artwork(n) && n.visible && matches!(n.kind, NodeKind::Layer { printable: true, template: false, .. }) && has_output_art(n))
    {
        return Err(bad(CMD, "Show a printable artwork layer first."));
    }
    let encode = |printing: bool| {
        let mut d = source.as_ref().clone();
        d.layers.retain(|l| {
            selected(l) || (printing && artwork(l) && l.visible && matches!(l.kind, NodeKind::Layer { printable: true, template: false, .. }))
        });
        for entry in d.layers.iter_mut().filter(|n| selected(n)) {
            let n = Arc::make_mut(entry);
            n.visible = !printing || Some(n.id) == marks;
            if let NodeKind::Layer { printable, .. } = &mut n.kind {
                *printable = n.visible;
            }
        }
        d.drop_lookup_cache();
        let settings = json!({"compatibility":"1.6","createLayers":printing,"preserveEditing":false,"includeNonPrinting":false,
                            "useArtboards":true,"range":"all"});
        fileio::check_linked_scripts(CMD, "pdf", st, &settings)?;
        fileio::check_linked_images(CMD, "pdf", st, &d, &settings)?;
        fileio::pdf::encode("document.exportPdf", &d, &settings)
    };
    // Finish both renders before any output is published. The engine's checked
    // writer never overwrites even if another job appears after preflight.
    let (a, mut notes) = encode(true)?;
    let (b, more) = encode(false)?;
    notes.extend(more);
    fileio::write_new_file(&print, &a)?;
    if let Err(e) = fileio::write_new_file(&cut, &b) {
        return Err(EngineError::Other(format!("Print PDF saved at {print}. Cut PDF not saved. {e}")));
    }
    Ok(json!({"print":print,"cut":cut,"warnings":fileio::note_texts(&notes)}))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use vectorcraft_testkit::TempDir;

    fn add_contour(s: &mut Session, x: f64) -> Result<()> {
        s.execute("layer.new", &json!({"name":"Knife"}))?;
        let id = s.execute("shape.rectangle", &json!({"x":x,"y":200,"width":72,"height":40}))?["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids":[id],"role":"cut"}))?;
        Ok(())
    }

    fn job() -> Result<Session> {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width":800,"height":600}))?;
        s.execute("shape.rectangle", &json!({"x":120,"y":100,"width":60,"height":30}))?;
        add_contour(&mut s, 320.)?;
        s.execute("cut.marks", &json!({}))?;
        Ok(s)
    }

    fn paths(doc: &Document) -> Vec<craft_geom::Rect> {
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

    #[test]
    fn matching_pages_keep_cut_paths_hidden_and_nonprinting_only_on_print() {
        let mut s = job().unwrap();
        let original = Arc::clone(&s.doc().unwrap().doc);
        let dir = TempDir::new("paired-pdf");
        s.execute(CMD, &json!({"folder":dir.to_string_lossy(),"name":"Panel"})).unwrap();
        assert!(Arc::ptr_eq(&original, &s.doc().unwrap().doc));
        let a = std::fs::read(dir.join("Panel_print.pdf")).unwrap();
        let b = std::fs::read(dir.join("Panel_cut.pdf")).unwrap();
        let page = |bytes: &[u8]| vectorcraft_pdf::info(bytes, None).unwrap().pages[0].boxes.clone();
        assert!(!page(&a).is_empty());
        assert_eq!(page(&a), page(&b));
        for file in [&a, &b] {
            assert!(!String::from_utf8_lossy(file).contains("/EmbeddedFiles"));
        }
        let mut reopened = vectorcraft_pdf::import(&a).unwrap();
        let hidden = reopened.layers.iter().find(|l| l.name.as_deref() == Some("Knife")).unwrap();
        assert!(!hidden.visible);
        assert!(matches!(hidden.kind, NodeKind::Layer { printable: false, .. }));
        let all = paths(&reopened);
        reopened.layers.retain(|l| l.visible);
        let print = paths(&reopened);
        // Inspect every path in the cut PDF, including any hidden content.
        let cut = paths(&vectorcraft_pdf::import(&b).unwrap());
        let has = |v: &[craft_geom::Rect], x: f64| v.iter().any(|r| (r.x0 - x).abs() < 0.01);
        assert!(has(&all, 320.));
        assert!(has(&print, 120.) && !has(&print, 320.), "{print:?}");
        assert!(has(&cut, 320.) && !has(&cut, 120.), "{cut:?}");
        let marks = |v: Vec<craft_geom::Rect>| v.into_iter().filter(|r| r.x1 < 100. || r.x0 > 700.).collect::<Vec<_>>();
        let left = marks(print);
        assert!(left.len() >= 3, "{left:?}");
        assert_eq!(left, marks(cut));
    }

    #[test]
    fn an_existing_second_file_or_invalid_suffix_leaves_no_first_file() {
        let mut s = job().unwrap();
        let dir = TempDir::new("paired-collision");
        let cut = dir.join("Panel_corte.pdf");
        std::fs::write(&cut, b"previous").unwrap();
        for suffix in ["_corte", "_PRINT", "/other"] {
            assert!(s.execute(CMD, &json!({"folder":dir.to_string_lossy(),"name":"Panel","cutSuffix":suffix})).is_err());
            assert!(!dir.join("Panel_print.pdf").exists());
        }
        assert_eq!(std::fs::read(cut).unwrap(), b"previous");
    }

    #[test]
    fn choosing_one_of_two_cut_layers_excludes_the_other_from_print() {
        let mut s = job().unwrap();
        add_contour(&mut s, 520.).unwrap();
        let dir = TempDir::new("paired-choice");
        let mut p = json!({"name":"Panel","folder":dir.to_string_lossy(),"printSuffix":"-art","cutSuffix":"_corte"});
        assert!(s.execute(CMD, &p).is_err());
        assert!(!dir.join("Panel-art.pdf").exists());
        p["cut"] = json!(candidates(&s.doc().unwrap().doc).cut[0]);
        s.execute(CMD, &p).unwrap();
        assert!(dir.join("Panel_corte.pdf").exists());
        let bytes = std::fs::read(dir.join("Panel-art.pdf")).unwrap();
        let mut reopened = vectorcraft_pdf::import(&bytes).unwrap();
        // A fill and its stroke can reopen as separate paths. Check the
        // location of every contour rather than counting PDF paint operations.
        let chosen = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(p["cut"].as_u64().unwrap())).unwrap();
        let x = chosen.geometric_bounds().unwrap().x0;
        let all = paths(&reopened);
        assert!(all.iter().any(|r| (r.x0 - x).abs() < 0.01));
        assert!(all.iter().filter(|r| (r.x0 - 320.).abs() < 0.01 || (r.x0 - 520.).abs() < 0.01).all(|r| (r.x0 - x).abs() < 0.01));
        reopened.layers.retain(|l| l.visible);
        let print = paths(&reopened);
        assert!(!print.iter().any(|r| (r.x0 - 320.).abs() < 0.01 || (r.x0 - 520.).abs() < 0.01));
    }
}
