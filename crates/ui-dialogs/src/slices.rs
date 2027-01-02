//! Object → Slice → Slice Options… and Divide Slices….
//!
//! Slice Options (`sliceOptions`, also a double click with the Slice Selection tool) edits the
//! selected slices' options: fields `kind` (`image`, `noImage`, `htmlText`), `name`, `url`,
//! `target`, `message`, `alt`, `cellText`, `hAlign`, `vAlign` and `background` (`null`,
//! `"matte"` or `"#rrggbb"`). OK runs `object.slice.options`.
//!
//! Divide Slices (`divideSlices`): `rows` and `columns` (a count or, with `rowsBy` or `columnsBy`
//! `"size"`, a length in points; `null` while the axis is off). OK runs `object.slice.divide`.

use craft::draw::ui::slice::{
    DivideBy, DivideSlices, DivideSlicesDialog, SliceBackground, SliceCellAlign, SliceCellVAlign, SliceKind, SliceOptions, SliceOptionsDialog,
};
use craft::theme::Srgba;
use serde_json::{Map, Value, json};
use vectorcraft_doc::NodeId;

use crate::VectorcraftApp;
use crate::lengths::general_lengths;

/// The dialog kind of Slice Options.
pub const OPTIONS: &str = "sliceOptions";
/// The dialog kind of Divide Slices.
pub const DIVIDE: &str = "divideSlices";

/// The document, its revert count and the effective slice selection used when opening either dialog.
#[derive(PartialEq)]
struct Target {
    document: u64,
    reverts: u64,
    slices: Vec<NodeId>,
}

impl Target {
    fn new(document: u64, reverts: u64, mut slices: Vec<NodeId>) -> Self {
        slices.sort_unstable();
        Self { document, reverts, slices }
    }

    fn current(app: &VectorcraftApp) -> Option<Self> {
        let st = app.session().active()?;
        Some(Self::new(st.uid, st.reverts, app.session().selected_slice_ids()))
    }

    /// Whether the active document is the opening one, reverted since the dialog opened.
    fn reverted(&self, app: &VectorcraftApp) -> bool {
        app.session().active().is_some_and(|st| st.uid == self.document && st.reverts != self.reverts)
    }
}

/// The command's key of each slice type, alignment and vertical alignment.
const KINDS: [(&str, SliceKind); 3] = [("image", SliceKind::Image), ("noImage", SliceKind::NoImage), ("htmlText", SliceKind::HtmlText)];
const ALIGNS: [(&str, SliceCellAlign); 4] =
    [("default", SliceCellAlign::Default), ("left", SliceCellAlign::Left), ("center", SliceCellAlign::Center), ("right", SliceCellAlign::Right)];
const VALIGNS: [(&str, SliceCellVAlign); 5] = [
    ("default", SliceCellVAlign::Default),
    ("top", SliceCellVAlign::Top),
    ("middle", SliceCellVAlign::Middle),
    ("baseline", SliceCellVAlign::Baseline),
    ("bottom", SliceCellVAlign::Bottom),
];

/// The command's key of `value`.
fn key_of<T: Copy + PartialEq>(table: &[(&'static str, T)], value: T) -> &'static str {
    table.iter().find(|(_, v)| *v == value).map_or("", |(k, _)| *k)
}

/// The value of the command's `key`; the default for a key the table lacks.
fn value_of<T: Copy + Default>(table: &[(&str, T)], key: &str) -> T {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or_default()
}

/// The dialog's options from the answer of `object.slice.options`.
fn options_of(v: &Map<String, Value>) -> SliceOptions {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let mut o = SliceOptions::default();
    o.kind = value_of(&KINDS, &text("kind"));
    o.name = text("name");
    o.url = text("url");
    o.target = text("target");
    o.message = text("message");
    o.alt = text("alt");
    o.cell_text = text("text");
    o.h_align = value_of(&ALIGNS, &text("hAlign"));
    o.v_align = value_of(&VALIGNS, &text("vAlign"));
    o.background = match text("background").as_str() {
        "" => SliceBackground::None,
        "matte" => SliceBackground::Matte,
        hex => Srgba::from_hex(hex).map_or(SliceBackground::None, SliceBackground::Color),
    };
    o
}

/// The parameters of `object.slice.options` for the dialog's options.
fn options_json(o: &SliceOptions) -> Value {
    let background = match o.background {
        SliceBackground::Matte => "matte".to_string(),
        SliceBackground::Color(c) => c.to_hex(),
        _ => String::new(),
    };
    json!({
        "kind": key_of(&KINDS, o.kind), "name": o.name, "url": o.url, "target": o.target, "message": o.message, "alt": o.alt,
        "text": o.cell_text, "hAlign": key_of(&ALIGNS, o.h_align), "vAlign": key_of(&VALIGNS, o.v_align), "background": background,
    })
}

/// The parameters of `object.slice.divide`: per axis that is on, its count or its size.
fn divide_json(d: &DivideSlices) -> Value {
    let mut p = Map::new();
    for (by, count, size) in [(d.rows, "rows", "rowHeight"), (d.columns, "columns", "columnWidth")] {
        match by {
            Some(DivideBy::Count(n)) => p.insert(count.into(), json!(n)),
            Some(DivideBy::Size(s)) => p.insert(size.into(), json!(s)),
            _ => None,
        };
    }
    Value::Object(p)
}

/// Open Slice Options on the selected slices' options (those of the first one).
pub fn open_options(app: &mut VectorcraftApp) -> Result<Value, String> {
    let source = Target::current(app).ok_or("no document open")?;
    let v = app.session_mut().execute("object.slice.options", &json!({})).map_err(|e| e.to_string())?;
    let map = v.as_object().cloned().unwrap_or_default();
    let mut kinds = vec![SliceKind::Image, SliceKind::NoImage];
    if map.get("htmlText").and_then(Value::as_bool).unwrap_or(false) {
        kinds.push(SliceKind::HtmlText);
    }
    let dialog = SliceOptionsDialog::new(options_of(&map)).kinds(&kinds);
    crate::host::open_held(app, dialog, move |app, o: &SliceOptions| apply(app, &source, "object.slice.options", options_json(o)))
        .ok_or("no window")?;
    Ok(Value::Null)
}

/// Open Divide Slices: two rows and two columns, the sizes halving the first selected slice.
pub fn open_divide(app: &mut VectorcraftApp) -> Result<Value, String> {
    let lengths = general_lengths(app);
    let st = app.session().active().ok_or("no document open")?;
    let selected = app.session().selected_slice_ids();
    let first = selected.iter().find_map(|id| st.doc.slice_bounds(*id));
    let source = Target::new(st.uid, st.reverts, selected);
    let (w, h) = first.map_or((50.0, 50.0), |r| (r.width() / 2.0, r.height() / 2.0));
    let dialog = DivideSlicesDialog::new(DivideSlices::new(Some(DivideBy::Count(2)), Some(DivideBy::Count(2)))).lengths(lengths).start_sizes(h, w);
    crate::host::open_held(app, dialog, move |app, d: &DivideSlices| apply(app, &source, "object.slice.divide", divide_json(d)))
        .ok_or("no window")?;
    Ok(Value::Null)
}

/// Runs a slice dialog's OK on the document and slices it opened with. A refusal keeps the dialog open with
/// what was typed and the reason under its rows.
fn apply(app: &mut VectorcraftApp, source: &Target, cmd: &str, params: Value) -> Result<(), String> {
    if source.reverted(app) {
        return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").to_owned());
    }
    if Target::current(app).as_ref() != Some(source) {
        return Err(tl_later!("The slice selection changed while the dialog was open.").to_owned());
    }
    app.run(cmd, params).map(|_| ())
}
