//! Effect > Warp uses the existing modal and live-effect commands, without changing envelope art. The dialogs are the
//! hosted ones: values go in through the host's `set_json_field`, as `ui.dialog.set` sets them, and a frame is the
//! app's dialog pump.

use craft::ui::dialog::{DialogHost, DialogId};
use serde_json::Value;

use crate::VectorcraftApp;

pub(super) use crate::testing::windowed;

include!("../tests/support/dialogs/tests_warp.rs");
