//! The lock and the reset for the process-wide proof view and color settings.

use std::sync::Mutex;

include!("../../engine/src/tests/support/shared/colormgmt.rs");

impl Default for DefaultView {
    fn default() -> Self {
        Self::new()
    }
}
