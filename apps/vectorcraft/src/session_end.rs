//! The frame that ends the app when the system ends the session.
//!
//! The part that hears from the system (`windows_session_end`, `unix_session_end`) leaves a [`Note`]
//! and has a frame run. That frame writes recovery copies of the unsaved changes
//! ([`VectorcraftApp::session_ends`]) and closes the window.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use vectorcraft_ui_egui::VectorcraftApp;

/// What ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ends {
    /// The session, and the app with it.
    Session,
    /// Only the app, for an installer, which then closes the window. That close asks about unsaved changes.
    #[cfg(any(windows, test))]
    App,
    /// Nothing yet: the system asks whether the session or the app may end.
    #[cfg(any(windows, test))]
    Asked,
}

/// What the app was told ends, until a frame takes it. Clones share the note, so another thread can leave it.
#[derive(Clone, Default)]
pub(crate) struct Note(Arc<Mutex<Option<Ends>>>);

impl Note {
    fn get(&self) -> MutexGuard<'_, Option<Ends>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn tell(&self, ends: Ends) {
        *self.get() = Some(ends);
    }

    /// Notes that the system asks ([`Ends::Asked`]), unless the note already says what ends.
    #[cfg(any(windows, test))]
    pub(crate) fn ask(&self) {
        self.get().get_or_insert(Ends::Asked);
    }

    /// What ends, when the system has said so since the last call.
    pub(crate) fn take(&self) -> Option<Ends> {
        self.get().take()
    }

    /// Does the note wait for a frame?
    #[cfg(any(windows, test))]
    pub(crate) fn waits(&self) -> bool {
        self.get().is_some()
    }
}

thread_local! {
    static TOLD: Note = Note::default();
}

/// The note that the frames of this thread's window take.
pub(crate) fn note() -> Note {
    TOLD.with(Note::clone)
}

/// The part of a frame that keeps recovery copies of the unsaved changes when the system has said that the
/// session or the app ends → whether the app closes now. When the system only asks, the rest of the frame starts the
/// copies in the background.
pub(crate) fn in_frame(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    let Some(ends) = note().take() else { return false };
    #[cfg(any(windows, test))]
    if ends == Ends::Asked {
        app.session_may_end();
        return false;
    }
    app.session_ends(ends == Ends::Session);
    let closes = app.quits();
    if closes {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    closes
}
