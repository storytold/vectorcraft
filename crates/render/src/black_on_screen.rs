//! Whether previews show pure CMYK black (C=M=Y=0, K=100%) as RGB black, as Preferences › Appearance of Black › On
//! Screen sets it. The canvas passes the preference in its own options. A preview takes it from here with
//! [`crate::RenderOptions::for_preview`].

use std::sync::{Mutex, MutexGuard, PoisonError};

use vectorcraft_doc::process_setting::{ProcessSetting, SavedSetting, Setter};

/// The setting of the whole process. It starts as the preference does by default.
static RICH_BLACK: Mutex<ProcessSetting<bool>> = Mutex::new(ProcessSetting::new(true));

/// [`RICH_BLACK`], locked.
fn rich_black() -> MutexGuard<'static, ProcessSetting<bool>> {
    RICH_BLACK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether previews show pure CMYK black as RGB black. A kept preview has it in its key, and a job that draws a preview
/// later takes the options made when the preview was asked for.
pub fn rich_black_on_screen() -> bool {
    *rich_black().get()
}

/// Sets [`rich_black_on_screen`] by `setter`, which can take it back ([`take_back_rich_black_on_screen`]).
pub fn set_rich_black_on_screen_by(rich: bool, setter: Setter) {
    rich_black().set(rich, Some(setter));
}

/// This time, for [`take_back_rich_black_on_screen`] of what `setter` sets from now on.
pub fn save_rich_black_on_screen(setter: Setter) -> SavedSetting {
    rich_black().save(setter, |saved| rich_black().close(saved))
}

/// Takes back what the setter of `saved` set since ([`ProcessSetting::take_back`]).
pub fn take_back_rich_black_on_screen(saved: &SavedSetting) {
    rich_black().take_back(saved);
}
