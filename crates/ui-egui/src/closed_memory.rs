//! What the interface drops when documents close: the pictures drawn from them, their decoded images, what the renderers
//! keep of them and their save records. The documents File › Reopen Closed Document lists stay as the session keeps them.

use std::collections::HashSet;

use vectorcraft_ui_dialogs::panels::{asset_export, symbols};

use crate::{VectorcraftApp, io, panels};

/// How many frames pass between two looks for pictures of dropped art ([`forget_dropped_art`]).
pub(crate) const FRAMES_BETWEEN_SWEEPS: u32 = 64;

/// What [`release`] has left to do.
#[derive(Default)]
pub(crate) struct ClosedMemory {
    /// A document closed since the last [`release`].
    due: bool,
    /// The closed documents, by uid, that still have save records: one that reopens uses them again.
    records: HashSet<u64>,
    /// The frames since [`forget_dropped_art`] last ran.
    frames: u32,
    /// Decoded images of closed documents may be left: a render thread can decode or hold some after the close, and the
    /// clipboard or an open document can keep some of a closed document that can reopen.
    images: bool,
}

impl ClosedMemory {
    /// Documents `uids` closed.
    pub(crate) fn closed(&mut self, uids: &[u64]) {
        self.due |= !uids.is_empty();
        self.records.extend(uids);
    }

    /// Whether save records of any closed document are kept.
    #[cfg(test)]
    pub(crate) fn keeps_records(&self) -> bool {
        !self.records.is_empty()
    }
}

/// Runs once a frame, before anything is drawn. After a close, every renderer drops what it keeps, also of the documents
/// still open: the next frame each of them draws renders whole. A renderer kept in a static is a
/// [`vectorcraft_render::KeptRenderer`], which this reaches.
pub(crate) fn release(app: &mut VectorcraftApp, ctx: &egui::Context) {
    vectorcraft_ui_dialogs::graphics::begin_frame();
    drop_save_records(app);
    let open = &app.view_uids;
    app.closed_memory.frames += 1;
    if !std::mem::take(&mut app.closed_memory.due) {
        let mut released = false;
        for worker in [&mut app.canvas.worker, &mut app.canvas.fill_worker].into_iter().flatten() {
            released |= worker.forget_closed(open);
        }
        let waited = app.closed_memory.frames >= FRAMES_BETWEEN_SWEEPS;
        if released || waited {
            app.closed_memory.frames = 0;
            forget_dropped_art(ctx);
            vectorcraft_ui_dialogs::graphics::bound_drawings(ctx);
            if released || app.closed_memory.images {
                // Another render thread can still be drawing a closed document when one has released its caches.
                let held = forget_images(app);
                // The clipboard or an open document can let go of an image of a listed closed document at any time.
                app.closed_memory.images = held || !waited || !app.session.closed_documents().is_empty();
            }
        }
        return;
    }
    app.closed_memory.frames = 0;
    for worker in [&mut app.canvas.worker, &mut app.canvas.fill_worker].into_iter().flatten() {
        worker.release_closed(open);
    }
    app.canvas.release_closed(open);
    app.flattener_preview.release_closed(open);
    vectorcraft_render::release_kept_renderers();
    panels::navigator::retain_open(ctx, open);
    panels::transparency::retain_open(ctx, open);
    panels::graphic_styles::retain_open(ctx, open);
    forget_dropped_art(ctx);
    asset_export::forget_closed_thumbs(open);
    vectorcraft_ui_dialogs::graphics::forget_drawings(ctx);
    // The render threads release what they keep later, so the images are looked at again after this.
    forget_images(app);
    app.closed_memory.images = true;
}

/// Drops the decoded images that no open document, undo step of one or the clipboard can show. A closed document that
/// reopens decodes its images again. Returns whether a draw still holds some of them.
fn forget_images(app: &VectorcraftApp) -> bool {
    vectorcraft_render::forget_closed_images(&app.session.images_only_closed())
}

/// Drops the pictures of patterns and symbols that no document holds any more: they name the art they show and no
/// document.
fn forget_dropped_art(ctx: &egui::Context) {
    panels::swatches::forget_dropped_patterns();
    symbols::forget_dropped_symbols(ctx);
}

/// Drops the save records of the closed documents that can no longer reopen from what the session keeps of them. A save
/// still under way keeps them until it has ended.
fn drop_save_records(app: &mut VectorcraftApp) {
    if app.closed_memory.records.is_empty() {
        return;
    }
    let mut records = std::mem::take(&mut app.closed_memory.records);
    records.retain(|uid| {
        let open = app.view_uids.contains(uid);
        let can_reopen = app.session.closed_documents().iter().any(|d| d.uid() == *uid) || app.closed_docs.is_reading(*uid);
        !open && (can_reopen || !io::save::forget_closed(app, *uid))
    });
    app.closed_memory.records = records;
}
