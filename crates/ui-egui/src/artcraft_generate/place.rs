//! Reads a saved picture for the panel's previews and places one in the drawing.

use std::fs::File;
use std::path::{Path, PathBuf};

use craft::artcraft_account::generate::JobId;
use egui::ColorImage;
use serde_json::{Value, json};

use crate::VectorcraftApp;

/// The largest file read.
const MOST_BYTES: u64 = 256 * 1024 * 1024;
/// The most bytes one decoded picture takes.
const MOST_DECODED: u64 = 1024 * 1024 * 1024;

/// A picture the person asked to place, once its file is read.
pub(super) struct Placing {
    pub(super) id: JobId,
    /// Also trace it.
    pub(super) trace: bool,
    /// The active drawing's ID and revert count when placement was requested.
    pub(super) drawing: (u64, u64),
    /// `None` while the file is read.
    pub(super) read: Option<Result<Bytes, String>>,
}

/// The bytes of a picture's file, with the name the placed image takes.
pub(super) struct Bytes {
    name: String,
    base64: String,
}

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    craft_image_codecs::read_bounded(File::open(path)?, MOST_BYTES)
}

/// Reads the file at `path` for [`place`]. The name has neither the description nor the account in it.
pub(super) fn bytes(path: &Path) -> Result<Bytes, String> {
    let bytes = read(path).map_err(|error| error.to_string())?;
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or("png");
    Ok(Bytes { name: format!("Picture.{extension}"), base64: vectorcraft_format::base64_encode(&bytes) })
}

/// The picture at `path`, at most `side` pixels wide and high.
pub(super) fn preview(path: &Path, side: u32) -> Option<ColorImage> {
    let mut options = craft_image_codecs::DecodeOptions::default();
    options.limits.max_alloc = MOST_DECODED;
    let decoded = craft_image_codecs::decode_with(&read(path).ok()?, &options).ok()?;
    let (width, height) = (decoded.width(), decoded.height());
    let full = image::RgbaImage::from_raw(width, height, decoded.into_rgba8(&options.limits).ok()?)?;
    let scale = (f64::from(side) / f64::from(width.max(height).max(1))).min(1.0);
    let scaled = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
    let small = if scale < 1.0 { image::imageops::thumbnail(&full, scaled(width), scaled(height)) } else { full };
    let size = [small.width() as usize, small.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, small.as_raw()))
}

/// The active drawing's ID and revert count.
pub(super) fn active_drawing(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|doc| (doc.uid, doc.reverts))
}

/// Places the picture embedded in the drawing `drawing`, centered on its first artboard, and as large as that when the
/// picture is larger. One undo step.
pub(super) fn place(app: &mut VectorcraftApp, picture: &Bytes, drawing: (u64, u64), trace: bool) -> Result<(), String> {
    match active_drawing(app) {
        Some(active) if active == drawing => {}
        Some((uid, _)) if uid == drawing.0 => {
            return Err(tl!("The picture was not placed because the drawing was reverted. It is still in Recent Pictures.").into());
        }
        _ => return Err(tl!("The picture was not placed because another drawing is open now. It is still in Recent Pictures.").into()),
    }
    let mut params = json!({"name": picture.name, "dataBase64": picture.base64});
    let info = app.run("file.place.info", params.clone())?;
    let board = app.session.active().and_then(|open| open.doc.artboards.first()).map(|board| board.rect);
    if let Some(board) = board {
        let larger = |side: &str, room: f64| info[side].as_f64().is_some_and(|length| length > room);
        if larger("width", board.width()) || larger("height", board.height()) {
            params["rect"] = json!([board.x0, board.y0, board.width(), board.height()]);
        } else {
            params["at"] = json!([board.center().x, board.center().y]);
        }
    }
    app.run("file.place", params)?;
    if !trace {
        app.status(tl!("Picture placed."));
        return Ok(());
    }
    let traced: Result<Value, String> = crate::trace_runs::start(app, "imageTrace.make", json!({"preset": "Default"}), false);
    if let Err(error) = traced {
        let error = crate::i18n::msg(&error);
        app.status(crate::i18n::fmt(tl!("The picture was placed, and it could not be traced: {error}"), &[("error", &error)]));
    }
    Ok(())
}

/// The folder of the pictures: the one of the newest saved picture, else `pictures`.
pub(super) fn folder(newest: Option<&Path>, pictures: &Path) -> Option<PathBuf> {
    let newest = newest.and_then(Path::parent).filter(|folder| folder.is_dir());
    newest.or_else(|| pictures.is_dir().then_some(pictures)).map(Path::to_owned)
}
