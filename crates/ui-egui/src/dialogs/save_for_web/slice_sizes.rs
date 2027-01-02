//! The size and the download time under the encoded panes of a document saved as slices: those of the files Save
//! writes for the image slices, together.
//!
//! A pane's picture is one encode of the whole image. The slice files are encoded on a job, one after the other, and
//! the pane gets their size when the last one is done. Until then it shows the size it had, and a pane that has shown
//! none waits. New encodes of the panes drop the measurements in progress: a job stops after the file it encodes.
//! Where jobs run on the interface thread (the web), each frame encodes one file, also when
//! egui runs its pass again.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Weak};

use craft::ui::patterns::form_dialogs::WebVariant;
use craft::ui::shell::WindowDialogs;
use vectorcraft_doc::Document;
use vectorcraft_engine::cmd::webexport::{self, WebRender, WebSettings};
use vectorcraft_engine::guard::catch_panic;

use crate::VectorcraftApp;

/// Shown in a pane whose measurement ended without an answer.
const NOT_MEASURED: &str = "the size of the slice files could not be measured";

/// The pixels (`[x0, y0, x1, y1]`) of an image file in the rendering.
type FilePixels = [u32; 4];

/// The sizes of the slice files that the dialog's panes show.
#[derive(Default)]
pub(super) struct SliceSizes {
    /// The image files of the last rendering asked for, by what they depend on.
    files: Option<(String, Arc<[FilePixels]>)>,
    /// The size each pane last showed, by its index.
    shown: [Option<u64>; 3],
    /// The panes whose files are to be encoded, one pane after the other: the first one's turn is now.
    measuring: VecDeque<Measuring>,
    /// The jobs that encode them, one at a time.
    lane: crate::background::Lane,
    /// The frame ([`frame_of`]) in which the last step started.
    stepped: Option<u64>,
}

/// The files of one pane.
struct SliceFiles {
    doc: Arc<Document>,
    render: Arc<WebRender>,
    settings: WebSettings,
    files: Arc<[FilePixels]>,
}

/// The size of the files a step encodes, or why one of them could not be.
type StepSize = Receiver<Result<u64, String>>;

/// A pane whose files are to be encoded.
struct Measuring {
    /// The pane, without its size.
    variant: WebVariant,
    /// The only lasting reference: a job stops once it is gone.
    files: Arc<SliceFiles>,
    /// The size of the files before the running step.
    bytes: u64,
    /// The index of the file after the running step.
    next: usize,
    /// The running step, `None` before the pane's turn.
    step: Option<StepSize>,
}

/// The size of the files `range` of `files` together, as far as they are still wanted.
fn encoded_size(files: &Weak<SliceFiles>, range: Range<usize>) -> Result<u64, String> {
    let mut bytes = 0;
    for at in range {
        let Some(f) = files.upgrade() else { break };
        let Some(px) = f.files.get(at) else { return Err(NOT_MEASURED.to_string()) };
        bytes += webexport::file_size(&f.doc, &f.render, *px, &f.settings)? as u64;
    }
    Ok(bytes)
}

/// Encodes the files of `files` from `from` on, one of them where jobs run inline and all of them elsewhere. Returns
/// where the size arrives and the index of the file after the last one encoded.
fn encode_from(app: &VectorcraftApp, ctx: &egui::Context, files: &Arc<SliceFiles>, from: usize) -> (StepSize, usize) {
    let jobs = app.jobs();
    let next = if jobs.runs_inline() { from + 1 } else { files.files.len() };
    let (send, receive) = channel();
    let (files, ctx, viewport) = (Arc::downgrade(files), ctx.clone(), ctx.viewport_id());
    app.web_export.slice_sizes.lane.push(
        &*jobs,
        "save-for-web-sizes",
        Box::new(move |_| {
            let size = catch_panic(|| encoded_size(&files, from..next)).unwrap_or_else(Err);
            // The pane may have been asked for again meanwhile: nobody waits for this size.
            let _ = send.send(size);
            ctx.request_repaint_of(viewport);
        }),
    );
    (receive, next)
}

/// The image files Save writes with `s`, whose rendering `render` was made under `key`. Empty when none of the slices of
/// a page is an image, and when Save refuses the slices, as with Selected Slices and none selected: the status line
/// then gives the reason, and the pane keeps its picture, on which the slices are clicked.
fn image_files(app: &mut VectorcraftApp, key: &str, render: &WebRender, s: &WebSettings) -> Arc<[FilePixels]> {
    let key = format!("{key}:{:?}:{:?}:{}:{}", s.slices, s.output, s.without_slices(), super::art_key(app));
    if let Some((_, files)) = app.web_export.slice_sizes.files.as_ref().filter(|(k, _)| *k == key) {
        return files.clone();
    }
    let trim = super::Look::of(app).trim;
    let files = app.session.with_layout_now(|session| {
        let st = session.active().ok_or("no document")?;
        super::with_trim_inner_lobes(trim & 1 != 0, || webexport::image_files(st, s, render))
    });
    let files: Arc<[FilePixels]> = match files {
        Ok(files) => files.into(),
        Err(e) => {
            app.status(e);
            Arc::new([])
        }
    };
    app.web_export.slice_sizes.files = Some((key, files.clone()));
    files
}

/// Ends every measurement: the panes that show are encoded again.
pub(super) fn drop_all(app: &mut VectorcraftApp) {
    app.web_export.slice_sizes.measuring.clear();
}

/// Returns `variant` with its original size when Save writes the whole image and with 0 bytes when Save writes no
/// image. While [`answer`] measures slice files, the variant keeps the pane's previous size. Returns `None` only
/// when the pane is waiting for its first size.
pub(super) fn with_size(app: &mut VectorcraftApp, mut variant: WebVariant, key: &str, render: &Arc<WebRender>, s: WebSettings) -> Option<WebVariant> {
    let files = image_files(app, key, render, &s);
    let index = variant.index;
    if files.is_empty() {
        variant.bytes = 0;
    }
    if files.is_empty() || *files == [[0, 0, render.width, render.height]] {
        note_shown(app, &variant);
        return Some(variant);
    }
    let doc = app.session.active()?.doc.clone();
    let files = Arc::new(SliceFiles { doc, render: render.clone(), settings: s, files });
    let sizes = &mut app.web_export.slice_sizes;
    sizes.measuring.push_back(Measuring { variant: variant.clone(), files, bytes: 0, next: 0, step: None });
    variant.bytes = sizes.shown.get(index).copied().flatten()?;
    Some(variant)
}

/// Keeps the size `variant` shows for its pane.
fn note_shown(app: &mut VectorcraftApp, variant: &WebVariant) {
    if let Some(shown) = app.web_export.slice_sizes.shown.get_mut(variant.index) {
        *shown = Some(variant.bytes);
    }
}

/// Drops measurements for hidden panes, takes the result of the running step, gives its pane the size when that was
/// the last step, and starts the next one. Where jobs run inline, a further pass of the frame leaves the next step to
/// the next frame.
pub(super) fn answer(app: &mut VectorcraftApp, ctx: &egui::Context, host: &WindowDialogs) {
    let inline = app.jobs().runs_inline();
    let sizes = &mut app.web_export.slice_sizes;
    if sizes.measuring.is_empty() {
        return;
    }
    let visible = super::visible_panes(host);
    sizes.measuring.retain(|m| m.variant.index < visible);
    let Some(mut m) = sizes.measuring.pop_front() else { return };
    if inline && sizes.stepped == Some(frame_of(ctx)) {
        sizes.measuring.push_front(m);
        ctx.request_repaint();
        return;
    }
    let arrived = match m.step.as_ref().map(Receiver::try_recv) {
        None => Ok(0),
        Some(Ok(size)) => size,
        Some(Err(TryRecvError::Disconnected)) => Err(tl!(NOT_MEASURED).to_string()),
        Some(Err(TryRecvError::Empty)) => {
            app.web_export.slice_sizes.measuring.push_front(m);
            return;
        }
    };
    match arrived {
        Err(e) => {
            let failed = WebVariant::failed(m.variant.index, m.variant.revision, e);
            super::on_dialog(host, |d| d.set_variant(failed));
        }
        Ok(bytes) => {
            m.bytes += bytes;
            m.step = None;
            if m.next < m.files.files.len() {
                app.web_export.slice_sizes.measuring.push_front(m);
            } else {
                m.variant.bytes = m.bytes;
                note_shown(app, &m.variant);
                super::on_dialog(host, |d| d.set_variant(m.variant));
            }
        }
    }
    start(app, ctx);
}

/// The main window's frame that runs now. All passes of a frame have the same number.
fn frame_of(ctx: &egui::Context) -> u64 {
    ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT)
}

/// Starts the next step of the pane whose turn it is.
fn start(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(mut m) = app.web_export.slice_sizes.measuring.pop_front() else { return };
    let (step, next) = encode_from(app, ctx, &m.files, m.next);
    (m.step, m.next) = (Some(step), next);
    let sizes = &mut app.web_export.slice_sizes;
    sizes.measuring.push_front(m);
    sizes.stepped = Some(frame_of(ctx));
}

#[cfg(test)]
mod tests;
