//! The part of `panels::actions` that builds apart from the app.

pub mod edits;
/// The function keys that play actions.
pub mod keys;
pub mod model;
pub mod playback;
pub mod recorded;

pub use crate::panels::actions::edits::{ACTION_OPTIONS, INSERT_MENU_ITEM, INSERT_SELECT_OBJECT, INSERT_STOP, NEW_ACTION};
pub use crate::panels::actions::keys::{FUNCTION_KEYS, FunctionKey, key_error};
pub use crate::panels::actions::playback::{CONTINUE_PLAYBACK, PAUSE_SECONDS, PLAYBACK_OPTIONS, PlaybackOptions, PlaybackSpeed};
pub(crate) use crate::panels::actions::playback::{has_stop, is_ui_step};

use crate::panels::actions::edits::{SELECT_OBJECT_STEP, select_object_params};
