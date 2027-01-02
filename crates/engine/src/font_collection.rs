use crate::cmd::bad;
use crate::font_export::{Destination, NOT_OVER_A_DRAWING, Style, export_saved_at, saved_family, saved_family_style};
use serde_json::{Value, json};
pub use vectorcraft_font::MAX_FONT_COLLECTION_BYTES;

const CMD: &str = "document.exportFontCollection";
/// The family styles a collection can hold, in face order.
pub const STYLES: [Style; 4] = [Style::Regular, Style::Italic, Style::Bold, Style::BoldItalic];
const COUNT_ERROR: &str = "Choose two to four drawings of one family for the collection.";

/// A font collection and the open drawings that supplied its faces, in face order.
pub struct FontCollection {
    pub bytes: Vec<u8>,
    pub documents: Vec<usize>,
    pub styles: Vec<Style>,
}

/// Reads the saved family and style, naming the drawing in any error's detail line.
fn drawing_family_style(drawing: &crate::DocState) -> Result<(String, Style), String> {
    saved_family_style(&drawing.doc).map_err(|mut error| {
        let title = drawing.title();
        if let Some((message, detail)) = error.split_once('\n') {
            let end = message.len() + 1 + detail.find('\n').unwrap_or(detail.len());
            error.insert_str(end, &format!(" ({title})"));
        } else {
            error.push_str(&format!("\n({title})"));
        }
        error
    })
}

/// The open drawings that make up the active drawing's family: every drawing whose saved family
/// matches the active drawing's, ordered Regular, Italic, Bold and Bold Italic. An error when the
/// other font settings of one of them cannot be read.
fn family_documents(session: &crate::Session) -> Result<Vec<usize>, String> {
    let active = session.doc().map_err(|e| e.to_string())?;
    let (family, _) = drawing_family_style(active)?;
    let mut members: Vec<(Style, usize)> = Vec::new();
    for (index, st) in session.documents().iter().enumerate() {
        if saved_family(&st.doc) == Some(family.as_str()) {
            members.push((drawing_family_style(st)?.1, index));
        }
    }
    members.sort_by_key(|&(style, index)| (STYLES.iter().position(|&s| s == style), index));
    Ok(members.into_iter().map(|(_, index)| index).collect())
}

/// The detail that names the drawing of a face that failed to export, such as "(Bold drawing)".
pub fn face_detail(style: Style) -> String {
    format!("({} drawing)", style.label())
}

/// The face format of a collection format: `ttf` for `ttc` and `otf` for `otc`.
fn face_format(format: &str) -> Result<&'static str, String> {
    match format {
        "ttc" => Ok("ttf"),
        "otc" => Ok("otf"),
        _ => Err("Choose TTC or OTC for a font collection.".into()),
    }
}

/// Checks that the drawings at `documents` (by default the active drawing's family) form one family
/// without compiling them, and returns the drawing indices and their styles in face order.
pub fn collection_documents(session: &crate::Session, format: &str, documents: Option<&[usize]>) -> Result<(Vec<usize>, Vec<Style>), String> {
    face_format(format)?;
    let documents = match documents {
        Some(list) => list.to_vec(),
        None => family_documents(session)?,
    };
    if !(2..=STYLES.len()).contains(&documents.len()) {
        return Err(COUNT_ERROR.into());
    }
    let mut family = None;
    let mut styles = Vec::with_capacity(documents.len());
    for &index in &documents {
        let st = session.documents().get(index).ok_or("Choose open drawings for the collection.")?;
        let (name, style) = drawing_family_style(st)?;
        if family.get_or_insert_with(|| name.clone()) != &name {
            return Err("Use the same family name in each drawing of the collection.".into());
        }
        if styles.contains(&style) {
            return Err("Use a different family style in each drawing of the collection.".into());
        }
        styles.push(style);
    }
    Ok((documents, styles))
}

/// Exports the drawings at `documents` (by default the active drawing's family) with their saved
/// font settings and packs them into one TTC (`ttc`) or OTC (`otc`) collection.
pub fn export_collection(session: &crate::Session, format: &str, documents: Option<&[usize]>) -> Result<FontCollection, String> {
    let face_format = face_format(format)?;
    let (documents, styles) = collection_documents(session, format, documents)?;
    let timestamp = crate::font_export::export_time(session);
    let faces = documents
        .iter()
        .zip(&styles)
        .map(|(&index, style)| {
            // The style goes in the detail line, after the message that is translated when shown.
            export_saved_at(&session.documents()[index].doc, face_format, timestamp).map_err(|error| {
                let separator = if error.contains('\n') { ' ' } else { '\n' };
                format!("{error}{separator}{}", face_detail(*style))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let faces: Vec<&[u8]> = faces.iter().map(Vec::as_slice).collect();
    let bytes = craft_font_store::encode_font_collection(&faces, MAX_FONT_COLLECTION_BYTES).map_err(|error| error.to_string())?;
    Ok(FontCollection { bytes, documents, styles })
}

/// Checks the format, `acknowledgeLoss` and `documents` that `p` gives, as the command does before
/// it reads any drawing, and returns the format and the listed drawing indices.
fn options(p: &Value) -> crate::Result<(&str, Option<Vec<usize>>)> {
    let format = p.get("format").and_then(Value::as_str).filter(|v| !v.is_empty()).ok_or_else(|| bad(CMD, "Specify a font collection format."))?;
    face_format(format).map_err(|e| bad(CMD, e))?;
    if p.get("acknowledgeLoss").is_some_and(|v| !v.is_boolean()) {
        return Err(bad(CMD, "acknowledgeLoss must be a boolean."));
    }
    let documents = p
        .get("documents")
        .map(|v| {
            let list = v.as_array().ok_or_else(|| bad(CMD, "Use an array of drawing indices for documents."))?;
            if !(2..=STYLES.len()).contains(&list.len()) {
                return Err(bad(CMD, COUNT_ERROR));
            }
            let mut indices = Vec::with_capacity(list.len());
            for item in list {
                let index = item.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(CMD, "Use whole-number drawing indices."))?;
                if indices.contains(&index) {
                    return Err(bad(CMD, "List each drawing once."));
                }
                indices.push(index);
            }
            Ok(indices)
        })
        .transpose()?;
    Ok((format, documents))
}

/// Checks the options a batch step gives before the batch opens a source file or selects a data set.
pub(crate) fn check_explicit_options(p: &Value) -> crate::Result<()> {
    options(p).map(|_| ())
}

pub(crate) fn command(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    let (format, documents) = options(p)?;
    let path = p.get("path").map(|v| v.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(CMD, "Specify a nonempty path."))).transpose()?;
    let destination = Destination { path, params: p, cmd: CMD, refusal: NOT_OVER_A_DRAWING };
    destination.check(session)?;
    let collection = export_collection(session, format, documents.as_deref()).map_err(|e| bad(CMD, e))?;
    let styles: Vec<_> = collection.styles.iter().map(|style| style.label()).collect();
    let result = destination.write(session, &collection.bytes, json!({"format":format,"documents":collection.documents,"styles":styles}))?;
    if path.is_some() {
        session.journal_query();
    }
    Ok(result)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::font_export::{KEY, UNREADABLE_SETTINGS};
    use craft_geom::{Affine, PathData, Rect, Shape};
    use vectorcraft_doc::{Appearance, Document, Node};

    fn drawing(session: &mut crate::Session, family: &str, style: &str) -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().ok_or_else(|| bad(CMD, "missing artboard"))?;
        for (index, ch) in ['A', 'B'].into_iter().enumerate() {
            let x = index as f64 * 640.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let outline = Affine::translate((x + 100., 100.)) * Rect::new(0., 0., 300., 700.).to_path(0.1);
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(CMD, error.to_string()))?;
        }
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":family,"features":{"style":style}}))?;
        Ok(())
    }

    fn faces(data: &[u8]) -> crate::Result<Vec<(String, usize)>> {
        let count = ttf_parser::fonts_in_collection(data).unwrap_or(0);
        (0..count)
            .map(|index| {
                let face = ttf_parser::Face::parse(data, index).map_err(|e| bad(CMD, e.to_string()))?;
                let name = face.names().into_iter().find(|record| record.name_id == 4).and_then(|record| record.to_string());
                let name = name.ok_or_else(|| bad(CMD, "a face without a full name"))?;
                let glyf = face.raw_face().table(ttf_parser::Tag::from_bytes(b"glyf")).map_or(0, |table| table.as_ptr() as usize);
                Ok((name, glyf))
            })
            .collect()
    }

    fn decoded(result: &Value) -> Vec<u8> {
        result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).unwrap_or_default()
    }

    #[test]
    fn family_collection_orders_styles_and_shares_identical_tables() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "bold")?;
        drawing(&mut session, "Poster", "regular")?;
        let result = session.execute(CMD, &json!({"format":"ttc"}))?;
        assert_eq!(result["styles"], json!(["Regular", "Bold"]));
        assert_eq!(result["documents"], json!([1, 0]));
        let data = decoded(&result);
        assert!(data.starts_with(b"ttcf"));
        let faces = faces(&data)?;
        let names: Vec<_> = faces.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Poster Regular", "Poster Bold"]);
        assert_ne!(faces[0].1, 0);
        assert_eq!(faces[0].1, faces[1].1, "identical outlines share one glyf table");
        Ok(())
    }

    #[test]
    fn only_successful_collection_file_exports_are_recorded_as_actions() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "regular")?;
        drawing(&mut session, "Poster", "bold")?;
        drawing(&mut session, "Other", "regular")?;
        drawing(&mut session, "Other", "bold")?;
        session.set_active(0);
        let folder = vectorcraft_testkit::TempDir::new("font-collection-journal");
        let start = session.journal.len();
        let mut params = json!({"format": "ttc", "documents": [0, 1]});

        assert!(session.execute(CMD, &params)?["dataBase64"].is_string());
        assert!(session.journal_for_action(start).is_empty());

        params["path"] = json!(folder.join("missing").join("poster.ttc"));
        assert!(session.execute(CMD, &params).is_err());
        assert!(session.journal_for_action(start).is_empty());

        let path = folder.join("poster.ttc");
        params["path"] = json!(path);
        session.execute(CMD, &params)?;
        assert!(path.is_file());
        let step = json!({"format": "ttc", "path": path});
        assert_eq!(session.journal_for_action(start), [(CMD.to_owned(), step.clone())], "the step leaves out the drawing indices");

        // Played with a drawing of another family active, the step exports that family.
        session.set_active(3);
        assert_eq!(session.execute(CMD, &step)?["documents"], json!([2, 3]));
        let names: Vec<_> = faces(&std::fs::read(&path).map_err(|e| bad(CMD, e.to_string()))?)?.into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Other Regular", "Other Bold"]);
        Ok(())
    }

    #[test]
    fn otc_collection_holds_cff_faces_in_the_listed_order() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "regular")?;
        drawing(&mut session, "Poster", "italic")?;
        drawing(&mut session, "Poster", "boldItalic")?;
        let result = session.execute(CMD, &json!({"format":"otc","documents":[2, 0]}))?;
        assert_eq!(result["styles"], json!(["Bold Italic", "Regular"]));
        let data = decoded(&result);
        let names: Vec<_> = faces(&data)?.into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Poster Bold Italic", "Poster Regular"]);
        for index in 0..2 {
            let face = ttf_parser::Face::parse(&data, index).map_err(|e| bad(CMD, e.to_string()))?;
            assert!(face.raw_face().table(ttf_parser::Tag::from_bytes(b"CFF ")).is_some());
        }
        Ok(())
    }

    #[test]
    fn collection_names_the_style_whose_drawing_fails_to_export() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "regular")?;
        drawing(&mut session, "Poster", "bold")?;
        // The saved settings stay, but no artboard maps to a character any more.
        session.execute("artboard.rename", &json!({"indices":[0, 1],"name":"Notes"}))?;
        let error = session.execute(CMD, &json!({"format":"ttc"})).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.ends_with("(Bold drawing)"), "{error}");
        let (message, _) = error.split_once('\n').ok_or_else(|| bad(CMD, format!("missing detail line: {error}")))?;
        assert!(!message.contains("Bold"), "{error}");
        Ok(())
    }

    #[test]
    fn font_exports_refuse_the_file_a_drawing_was_read_from_after_save_as() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "regular")?;
        drawing(&mut session, "Poster", "bold")?;
        let folder = std::env::temp_dir().join("vectorcraft-font-collection-save-as");
        let source = folder.join("source.svg").to_string_lossy().into_owned();
        let state = session.active_mut().ok_or_else(|| bad(CMD, "missing drawing"))?;
        state.path = Some(folder.join("saved.vcx").to_string_lossy().into_owned());
        state.links_from = Some(source.clone());
        for (cmd, format) in [(CMD, "ttc"), ("document.exportFont", "ttf")] {
            let error = session.execute(cmd, &json!({"format":format,"path":source})).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(error.contains("other than an open drawing"), "{cmd}: {error}");
        }
        Ok(())
    }

    /// The destination becomes a link to the drawing after the export checked it.
    #[test]
    fn a_font_export_refuses_a_late_link_to_an_open_drawing() -> crate::Result<()> {
        let failed = |e: std::io::Error| bad(CMD, e.to_string());
        let folder = vectorcraft_testkit::TempDir::new("font-late-link");
        let (source, font) = (folder.join("source.svg"), folder.join("Poster.ttc"));
        std::fs::write(&source, b"the drawing").map_err(failed)?;
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "regular")?;
        session.active_mut().ok_or_else(|| bad(CMD, "missing drawing"))?.path = Some(source.to_string_lossy().into_owned());
        let (path, params) = (font.to_string_lossy(), json!({}));
        let destination = Destination { path: Some(&path), params: &params, cmd: CMD, refusal: NOT_OVER_A_DRAWING };
        destination.check(&session)?;
        std::fs::hard_link(&source, &font).map_err(failed)?;
        let error = destination.write(&session, b"a font", json!({})).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains(NOT_OVER_A_DRAWING), "{error}");
        assert_eq!(std::fs::read(&source).map_err(failed)?, b"the drawing");
        Ok(())
    }

    #[test]
    fn collection_refuses_drawings_that_do_not_form_one_family() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "regular")?;
        let error = |session: &mut crate::Session, params: Value| session.execute(CMD, &params).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error(&mut session, json!({"format":"ttc"})).contains("two to four drawings"));
        drawing(&mut session, "Poster", "regular")?;
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, 1]})).contains("different family style"));
        assert!(error(&mut session, json!({"format":"ttc"})).contains("different family style"));
        drawing(&mut session, "Other", "bold")?;
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, 2]})).contains("same family name"));
        session.add_document(Document::new(600., 1000.), None);
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, 3]})).contains("Save font settings"));
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, 9]})).contains("open drawings"));
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, 0]})).contains("each drawing once"));
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, -1]})).contains("whole-number"));
        assert!(error(&mut session, json!({"format":"ttf","documents":[0, 2]})).contains("TTC or OTC"));
        assert!(error(&mut session, json!({"format":"ttc","documents":[0, 1, 2, 3, 3]})).contains("two to four drawings"));
        assert!(error(&mut session, json!({"format":"ttc","sample":"AB"})).contains("unknown parameter `sample`"));
        Ok(())
    }

    /// A drawing of the family whose other settings cannot be read stops the collection instead of being left out.
    #[test]
    fn a_family_drawing_with_unreadable_settings_stops_the_collection() -> crate::Result<()> {
        let mut session = crate::Session::new();
        drawing(&mut session, "Poster", "bold")?;
        let mut unreadable = session.doc()?.doc.as_ref().clone();
        unreadable.title = "Poster Bold".into();
        unreadable.unknown.insert(KEY.into(), json!({"family": "Poster", "margin": "wide"}));
        session.add_document(unreadable, None);
        drawing(&mut session, "Poster", "regular")?;
        for params in [json!({"format": "ttc"}), json!({"format": "ttc", "documents": [1, 2]})] {
            let error = session.execute(CMD, &params).err().map(|error| error.to_string()).unwrap_or_default();
            assert!(error.contains(UNREADABLE_SETTINGS), "{error}");
            assert!(error.lines().nth(1).is_some_and(|detail| detail.contains("wide") && detail.ends_with(" (Poster Bold)")), "{error}");
        }
        Ok(())
    }
}
