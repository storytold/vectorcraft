//! Reads a saved picture for the panel's previews and places one in the drawing.

use std::fs::File;
use std::path::{Path, PathBuf};

use craft::artcraft_account::generate::JobId;
use egui::ColorImage;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::ImagePolicies;
use vectorcraft_engine::cmd::place::PlaceRead;

use crate::VectorcraftApp;

/// The largest file read.
const MOST_BYTES: u64 = 256 * 1024 * 1024;
/// The most bytes one decoded picture takes.
const MOST_DECODED: u64 = 1024 * 1024 * 1024;

/// A picture the person asked to place, once it is decoded.
pub(super) struct Placing {
    pub(super) id: JobId,
    /// Also trace it.
    pub(super) trace: bool,
    /// The active drawing's ID and revert count when placement was requested.
    pub(super) drawing: (u64, u64),
    pub(super) step: Step,
}

/// How far a picture to place is.
pub(super) enum Step {
    /// A thread reads its file or decodes it.
    Running,
    /// The file as `file.place` takes it, or why it could not be read.
    Read(Result<Value, String>),
    /// The decoded picture, or why it could not be decoded.
    Decoded(Result<Box<PlaceRead>, String>),
}

/// Decodes a picture, on any thread.
pub(super) type Decode = Box<dyn FnOnce() -> vectorcraft_engine::Result<PlaceRead> + Send>;

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    craft_image_codecs::read_bounded(File::open(path)?, MOST_BYTES)
}

/// Reads the file at `path`, on any thread, and gives it as `file.place` takes it. The name of the placed image has neither
/// the description nor the account in it.
pub(super) fn params(path: &Path) -> Result<Value, String> {
    let bytes = read(path).map_err(|error| error.to_string())?;
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or("png");
    Ok(json!({"name": format!("Picture.{extension}"), "dataBase64": vectorcraft_format::base64_encode(&bytes)}))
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

/// An error for the person when `drawing` is not the active drawing any more or was reverted since.
fn check_drawing(app: &VectorcraftApp, drawing: (u64, u64)) -> Result<(), String> {
    match active_drawing(app) {
        Some(active) if active == drawing => Ok(()),
        Some((uid, _)) if uid == drawing.0 => {
            Err(tl!("The picture was not placed because the drawing was reverted. It is still in Recent Pictures.").into())
        }
        _ => Err(tl!("The picture was not placed because another drawing is open now. It is still in Recent Pictures.").into()),
    }
}

/// What to tell the person when `error` kept a picture from being placed.
fn could_not_read(error: &str) -> String {
    crate::i18n::fmt(tl!("The picture could not be read: {error}"), &[("error", error)])
}

/// Goes on from `step` with a picture for the drawing `drawing`: gives what decodes it on another thread, or places it.
pub(super) fn go_on(app: &mut VectorcraftApp, step: Step, drawing: (u64, u64), trace: bool) -> Result<Option<Decode>, String> {
    match step {
        Step::Running => Ok(None),
        Step::Read(Err(error)) | Step::Decoded(Err(error)) => Err(could_not_read(&error)),
        Step::Read(Ok(params)) => {
            check_drawing(app, drawing)?;
            let job = app.session.prepare_place(&params).map_err(|error| could_not_read(&error.to_string()))?;
            Ok(Some(Box::new(move || job.read())))
        }
        Step::Decoded(Ok(picture)) => {
            check_drawing(app, drawing)?;
            // Edit › Color Settings can have changed since the picture was decoded.
            let policies = app.session.active().map(|open| ImagePolicies::of(&open.doc));
            if let Some(policies) = policies.filter(|policies| !picture.follows(policies)) {
                return Ok(Some(Box::new(move || picture.with_policies(policies))));
            }
            place(app, *picture, trace)?;
            Ok(None)
        }
    }
}

/// Places the decoded `picture` in the active drawing, centered on its first artboard, and as large as that when the picture
/// is larger. One undo step.
fn place(app: &mut VectorcraftApp, picture: PlaceRead, trace: bool) -> Result<(), String> {
    crate::font_menu::dismiss_preview(app);
    let board = app.session.active().and_then(|open| open.doc.artboards.first()).map(|board| board.rect);
    let picture = if let Some(board) = board { picture.shrunk_into(board) } else { Ok(picture) };
    let placed = picture.and_then(|picture| app.session.place_read(picture));
    app.sync_views();
    let reply = placed.map_err(|error| error.to_string())?;
    let warnings = crate::placing::warnings(&reply);
    if trace {
        if let Err(error) = crate::trace_runs::start_placed(app, "imageTrace.make", json!({"preset": "Default"}), warnings.clone()) {
            tell_not_traced(app, &error, warnings);
        }
    } else if warnings.is_empty() {
        app.status(tl!("Picture placed."));
    } else {
        crate::placing::Placed::of(app, &reply).report(app);
    }
    Ok(())
}

/// Tells that the picture was placed and `error` kept it from being traced. The hover also lists the `warnings` of the
/// place.
pub(super) fn tell_not_traced(app: &mut VectorcraftApp, error: &str, warnings: Vec<String>) {
    let error = crate::i18n::msg(error);
    let status = crate::i18n::fmt(tl!("The picture was placed, and it could not be traced: {error}"), &[("error", &error)]);
    let notes = [vec![status.clone()], warnings].concat();
    crate::io::show_with_notes(app, status, notes);
}

/// The folder of the pictures: the one of the newest saved picture, else `pictures`.
pub(super) fn folder(newest: Option<&Path>, pictures: &Path) -> Option<PathBuf> {
    let newest = newest.and_then(Path::parent).filter(|folder| folder.is_dir());
    newest.or_else(|| pictures.is_dir().then_some(pictures)).map(Path::to_owned)
}
