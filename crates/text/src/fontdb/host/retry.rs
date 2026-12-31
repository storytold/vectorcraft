//! Where a face of a host's font index is, for an interface to show, and asking again for one that
//! failed (storytold/craft-contrib RFC-0034 section 5.3).

use super::{FaceRequest, FontDb, State};

/// Where a face of a host's font index that type asked for, and that hasn't been added, is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostFaceState {
    /// On its way: asked for, or being fetched.
    Pending,
    /// Its fetch failed, or its file failed its checks: asked for again only by
    /// [`FontDb::retry_host_face`], or once the host gives its indexes again.
    Failed,
}

impl HostFaceState {
    /// Its name in the commands' answers.
    pub fn as_str(self) -> &'static str {
        match self {
            HostFaceState::Pending => "pending",
            HostFaceState::Failed => "failed",
        }
    }
}

impl FontDb {
    /// Where the face is that type set in `family` and `style` asked of the host's indexes. `None`
    /// for a face no index lists, one type hasn't asked for and one that was added, and for a
    /// composite font of the name, which is the document's own (section 6). Asks for nothing.
    pub fn host_face_state(&self, family: &str, style: &str) -> Option<HostFaceState> {
        if !self.gives_host_families() || self.composite_font(family).is_some() {
            return None;
        }
        let host = self.host();
        match host.faces.get(&host.key_for(family, style)?)?.0 {
            State::Queued | State::Fetching(_) => Some(HostFaceState::Pending),
            State::Failed => Some(HostFaceState::Failed),
            State::Loaded => None,
        }
    }

    /// Asks the host again for the face of `family` and `style` when it failed: the host takes it
    /// with the next faces ([`FontDb::take_face_requests`]). Whether it had failed. Not an edit. A
    /// composite font of the name makes no difference: type of another document asked for the face.
    pub fn retry_host_face(&self, family: &str, style: &str) -> bool {
        if !self.gives_host_families() {
            return false;
        }
        let host = &mut *self.host();
        let Some(key) = host.key_for(family, style) else { return false };
        let Some((state @ State::Failed, _)) = host.faces.get_mut(&key) else { return false };
        *state = State::Queued;
        host.queue.push_back(key);
        host.states_changed += 1;
        true
    }

    /// Whether type set in `family` and `style` asks for the face `face`, by any spelling of the
    /// names that the host's indexes take for it.
    pub fn is_host_face(&self, face: &FaceRequest, family: &str, style: &str) -> bool {
        self.gives_host_families() && self.host().key_for(family, style).is_some_and(|key| key == face.key())
    }

    /// Whether the face `face` failed, and wasn't asked for again or added since.
    pub fn host_face_failed(&self, face: &FaceRequest) -> bool {
        self.host().faces.get(&face.key()).is_some_and(|(state, _)| *state == State::Failed)
    }

    /// Whether the host's indexes list `family`.
    pub fn is_host_family(&self, family: &str) -> bool {
        self.gives_host_families() && self.host().by_family.contains_key(&super::family_key(family))
    }

    /// Changes when a face of the host's indexes is asked for, fails or arrives, also where that
    /// changes no font (a face the database had already): what is worked out from
    /// [`FontDb::host_face_state`] is current while this and [`FontDb::generation`] stay the same.
    pub fn host_face_changes(&self) -> u64 {
        self.host().states_changed
    }

    fn gives_host_families(&self) -> bool {
        self.host_families_given.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests;
