//! `document.open` of an SVG whose images link to files: relative links are found in the SVG's
//! folder and stay linked (Links reports them), missing ones warn and are listed in
//! `missingLinks` with a placeholder; File → Place reads them the same way.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_doc::NodeKind;

use super::*;

include!("../../tests/support/cmd/fileio/tests_svgimport.rs");

#[test]
fn svg_open_sizing_prefers_the_command_then_the_file_handling_setting() {
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    let data = vectorcraft_format::base64_encode(source);
    let mut session = Session::new();
    let options = |mode: Option<&str>| {
        let mut params = json!({"name": "sizing.svg", "dataBase64": data});
        if let Some(mode) = mode {
            params["svgSizing"] = json!(mode);
        }
        params
    };
    let open = |session: &mut Session, mode| {
        let result = session.execute("document.open", &options(mode)).unwrap();
        assert_eq!(result["restored"], false, "{result}");
        session.doc().unwrap().doc.artboards[0].rect.width()
    };
    assert_eq!(open(&mut session, None), 96.0);
    assert_eq!(open(&mut session, Some("standard")), 72.0);
    session.execute("prefs.set", &json!({"key": "svgImportStandardSizing", "value": true})).unwrap();
    assert_eq!(open(&mut session, None), 72.0);
    assert_eq!(open(&mut session, Some("legacy")), 96.0);
    let tabs = session.docs.len();
    for invalid in [json!("invalid"), json!(true)] {
        let mut params = options(None);
        params["svgSizing"] = invalid;
        assert!(session.execute("document.open", &params).is_err());
        assert_eq!(session.docs.len(), tabs);
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), 96.0);
    }
    for params in [json!(null), json!({"svgSizing": null})] {
        super::open_bytes_with(&mut session, "sizing.svg", source, None, &params).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), 72.0);
    }
}

/// Templates use the selected SVG scale and carry it into later saves, without overwriting
/// the template. A failed read leaves the current document and its sizing unchanged.
#[test]
fn svg_templates_follow_the_sizing_preference_and_keep_it_for_save_as() {
    let source = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    let folder = Folder::new("template-sizing");
    let template = folder.file("template.svg");
    std::fs::write(&template, source).unwrap();
    for standard in [false, true] {
        let mut session = Session::new();
        session.execute("prefs.set", &json!({"key": "svgImportStandardSizing", "value": standard})).unwrap();
        session.execute("file.newFromTemplate", &json!({"path": template})).unwrap();
        let state = session.doc().unwrap();
        let rect = state.doc.artboards[0].rect;
        assert_eq!(rect.width(), if standard { 72.0 } else { 96.0 });
        assert!(state.path.is_none(), "a template opens as an untitled document");
        let uid = state.uid;
        let tabs = session.docs.len();
        let broken = json!({"name": "broken.svg", "dataBase64": vectorcraft_format::base64_encode(b"<svg")});
        assert!(session.execute("file.newFromTemplate", &broken).is_err());
        assert_eq!(session.docs.len(), tabs);
        assert_eq!(session.doc().unwrap().uid, uid);
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect, rect);
        let saved = folder.file(if standard { "standard.svg" } else { "legacy.svg" });
        session.execute("file.saveAs", &json!({"path": saved})).unwrap();
        let mut reopened = Session::new();
        reopened.execute("document.open", &json!({"path": saved, "svgSizing": if standard { "standard" } else { "legacy" }})).unwrap();
        assert_eq!(reopened.doc().unwrap().doc.artboards[0].rect, rect);
        assert_eq!(std::fs::read(&template).unwrap(), source);
    }
}

#[test]
fn finish_read_retries_links_and_text_layout_after_cancellation() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    use vectorcraft_doc::cancel::{self, CancelToken};

    let dir = Folder::new("retry-finish-read");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
        <image href="img/photo.png" width="150" height="100"/>
        <text x="10" y="130">Hello</text>
        </svg>"#;
    let settings = ColorSettings { ask_missing_open: true, ..Default::default() };
    let mut file = cms::with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        read_for_open_asking("art.svg", svg, Some(dir.file("art.svg")), &json!({}), true, false, true).unwrap()
    });
    assert!(file.read_left());
    std::fs::write(dir.file("img/photo.png"), png(300, 200)).unwrap();
    let state = |file: &ReadFile| {
        let (mut linked, mut laid_out) = (false, false);
        file.document().walk(|n| match &n.kind {
            NodeKind::Image(im) => linked |= im.link.as_ref().is_some_and(|l| l.hash.is_some()),
            NodeKind::Text(t) => laid_out |= t.cached_bounds.is_some(),
            _ => {}
        });
        (linked, laid_out)
    };
    let token = CancelToken::new();
    token.cancel();
    assert!(matches!(cancel::scope(&token, None, || file.finish_read()), Err(crate::EngineError::Cancelled)));
    assert_eq!(state(&file), (false, false));
    file.finish_read().unwrap();
    assert_eq!(state(&file), (true, true));
    assert!(!file.read_left());
}
