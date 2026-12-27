const SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#00ff00"/></svg>"##;

fn import_square(app: &mut VectorcraftApp) {
    run(app, "clipboard.importSvg", json!({"svg": SQUARE}));
}

fn copy_text(board: &Arc<Mutex<Board>>, text: &str) {
    copy_elsewhere(board, vec![(TEXT, text.as_bytes().to_vec())]);
}

/// What a paste selected: "path", "image" or the type's text.
fn kinds(app: &VectorcraftApp) -> Vec<String> {
    let kind = |n: &vectorcraft_doc::Node| match &n.kind {
        NodeKind::Path { .. } => "path".to_string(),
        NodeKind::Image(_) => "image".to_string(),
        NodeKind::Text(t) => t.plain_text(),
        other => format!("{other:?}"),
    };
    pasted(app).iter().map(kind).collect()
}

fn paste(app: &mut VectorcraftApp) -> Vec<String> {
    run(app, "select.none", json!({}));
    run(app, "edit.paste", json!({}));
    kinds(app)
}

/// [`app`], on a host with a change counter or without one.
fn app_with_counter(counter: bool) -> (VectorcraftApp, Arc<Mutex<Board>>) {
    let (mut app, board) = app();
    if !counter {
        app.services.clipboard_changes = None;
    }
    (app, board)
}

/// What a host's own check answers for each format asked for alone, or for all a paste reads.
type Answer = Result<Option<Flavor>, ClipboardError>;

/// The answers for the text, the copied files' paths and what a paste reads.
type Answers = Arc<Mutex<[Answer; 3]>>;

/// [`app_with_counter`] without a counter, on a host whose check gives [`Answers`].
fn app_with_check(text: Answer, files: Answer, any: Answer) -> (VectorcraftApp, Arc<Mutex<Board>>, Answers) {
    let (mut app, board) = app_with_counter(false);
    let answers = Arc::new(Mutex::new([text, files, any]));
    let read = Arc::clone(&answers);
    app.services.clipboard_check = Some(Box::new(move |formats| {
        let at = [&[TEXT][..], &[URI_LIST]].iter().position(|&alone| alone == formats).unwrap_or(2);
        read.lock().unwrap()[at].clone().map_err(Into::into)
    }));
    (app, board, answers)
}
