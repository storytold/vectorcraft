//! Copies of a session, for tests that run many calls from the same start.

use super::{DocState, Session, cmd};

/// What a document's layout, art and files depend on outside the document, in the whole process: the
/// fonts, the hyphenation exceptions and Language packs, the plug-ins, the reads of placed files,
/// the trimming of inner stroke lobes, the color settings in use and the color profiles that their
/// names stand for.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessInputs {
    fonts: u64,
    layout: u64,
    plugins: u64,
    placed: u64,
    trim: u64,
    colors: vectorcraft_color::cms::ColorSettings,
    profiles: u64,
}

impl ProcessInputs {
    /// The inputs as they are now.
    pub fn now() -> Self {
        Self {
            fonts: cmd::fonts::generation(),
            layout: vectorcraft_text::layout_inputs(),
            plugins: vectorcraft_plugins::registry::revision(),
            placed: vectorcraft_doc::placed_document::reads_state(),
            trim: vectorcraft_render::effects::stroke::trim_key(),
            colors: vectorcraft_color::cms::active_settings(),
            profiles: vectorcraft_color::cms::profiles_generation(),
        }
    }
}

impl Session {
    /// A session with a copy of each open document (its art, selection and undo history), the
    /// preferences, the paints and drawing mode for new art, the menu state, the recent colors and
    /// the journal. Each copy has a [`DocState::uid`] of its own. Everything else, such as the
    /// clipboard and the active tool, is as in a new session. A change in one of the two sessions
    /// is not seen in the other. As when a document opens, colors in the whole process are then drawn
    /// through the profiles of the copy's document in front.
    ///
    /// `None` while the session holds state that names one of its documents or that two sessions
    /// cannot both have: a running command or script, an open interaction or undo group, a document
    /// with a file, a recovery copy or fonts of its own, an action that records or recorded art, or a
    /// selected gradient stop, midpoint, freeform point or Appearance row, also one that an undo or
    /// redo step keeps.
    pub fn fork(&self) -> Option<Self> {
        let at_rest = |st: &DocState| {
            let open = st.interaction.is_some() || st.undo_group.is_some();
            let files = st.path.is_some() || st.recovery.is_some() || st.document_fonts.is_some();
            !open && !files && !st.steps_name_a_document()
        };
        let picked =
            self.gradient_stop.is_some() || self.gradient_mid.is_some() || self.freeform_point.is_some() || self.active_appearance_item.is_some();
        let running = self.depth != 0 || self.script_running() || self.explicit_undo_group.is_some();
        if picked || running || self.journal.names_art() || !self.docs.iter().all(at_rest) {
            return None;
        }
        let docs: Vec<DocState> = self.docs.iter().map(DocState::fork).collect();
        let uids: Vec<(u64, u64)> = self.docs.iter().zip(&docs).map(|(from, to)| (from.uid, to.uid)).collect();
        let mut paint = self.paint.clone();
        paint.rename_documents(|uid| uids.iter().find(|(from, _)| *from == uid).map_or(uid, |(_, to)| *to));
        let mut fork = Self {
            docs,
            active: self.active,
            prefs: self.prefs.clone(),
            paint,
            fill_active: self.fill_active,
            draw_mode: self.draw_mode,
            draw_inside: self.draw_inside,
            draw_mode_picks: self.draw_mode_picks,
            menu: self.menu.clone(),
            last_solid: self.last_solid,
            last_gradient: self.last_gradient.clone(),
            recent_colors: self.recent_colors.clone(),
            untitled_counter: self.untitled_counter,
            journal: self.journal.fork(&uids),
            shape_drawn: self.shape_drawn,
            activations: self.activations,
            history_budget: self.history_budget,
            composite_names: self.composite_names.clone(),
            composite_names_registered: self.composite_names_registered.clone(),
            ..Self::new()
        };
        // Colors are drawn through the profiles of this session's front document, as after an open.
        fork.sync_front_profiles();
        Some(fork)
    }
}
