/// The entries of the selected font sheet.
fn sheet(app: &VectorcraftApp) -> Vec<TextObject> {
    let state = app.session.active().unwrap();
    let group = state.doc.node(state.selection.objects[0]).unwrap();
    assert_eq!(group.name.as_deref(), Some("Font Sheet"));
    group
        .children()
        .unwrap()
        .iter()
        .map(|node| match &node.kind {
            NodeKind::Text(text) => (**text).clone(),
            _ => panic!("a font sheet holds only type"),
        })
        .collect()
}

/// Asserts that every entry of the selected font sheet starts on artboard `index`.
fn assert_on_artboard(app: &VectorcraftApp, index: usize, case: &str) {
    let board = app.session.active().unwrap().doc.artboards[index].rect;
    let entries = sheet(app);
    assert!(!entries.is_empty(), "{case}");
    for entry in &entries {
        let [.., x, _] = entry.xf.as_coeffs();
        assert!(x >= board.x0 && x <= board.x1, "{case}: entry at {x} lies outside artboard {index} {board:?}");
    }
}
