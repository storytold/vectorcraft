mod adjust;
mod aisave;
mod altmenubar;
mod automation;
mod autosave;
pub(super) mod background;
mod clipboard;
mod close_waits;
mod contextmenu;
mod contextwidget;
mod cut;
mod dialog_backdrop;
mod dialog_layout;
mod distortkeys;
mod document_drag;
mod drag_commands;
mod escape_deselects;
pub(super) mod folder;
pub(crate) mod font_menu;
mod fonts;
mod guide_escape;
mod home;
pub(super) mod labels;
mod last_filter;
mod lifecycle;
#[cfg(not(target_arch = "wasm32"))]
mod lossy_exports;
mod nativemenu;
mod nativeoptions;
mod numfields;
mod overprint;
mod paintchips;
pub(crate) mod panel_harness;
mod panel_scroll;
mod pastechords;
mod pathtype;
mod pdfoutput;
pub(super) mod picks;
mod place;
#[cfg(not(target_arch = "wasm32"))]
mod plugin_archives;
mod plugin_overlays;
pub(super) mod plugin_runs;
mod plugins;
mod preview_canvas;
mod printps;
mod printtiling;
mod quickpenbar;
mod quickpenwheel;
mod recolor;
mod recovery;
pub(super) mod removeanchors;
mod retype_runs;
mod rotateview;
mod ruler_origin;
mod save;
mod saveext;
mod screenmode;
mod script_check;
mod script_dialogs;
mod script_palettes;
mod script_print;
mod script_run;
mod script_window;
mod script_workspaces;
mod scripts_menu;
mod scrub;
mod selectall;
mod selectescape;
mod slices;
pub(super) mod svg;
mod svgsave;
pub(super) mod synthetic;
pub(super) mod sysclip;
mod sysclip_emf;
mod sysclip_guides;
mod sysclip_import;
mod tab_focus_keys;
mod tab_reorder;
pub(crate) mod taskbar;
mod toolescape;
mod trace_runs;
mod type_keys;
mod type_paste_asks;

/// Installed plug-ins are process-wide. Tests that install filter plug-ins under a name another
/// test also installs, or that check how plug-ins sharing a name are told apart, hold this lock
/// while their plug-ins are installed, so each sees only its own plug-ins under that name.
pub(super) static SHARED_PLUGIN_NAMES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Formats a decimal fixture with the system region used by the UI.
pub(crate) fn regional_text(text: &str) -> String {
    let decimal = craft::i18n::Format::new(&craft::i18n::Region::system(), craft::i18n::Digits::Latin).number_ungrouped(0.1, 1);
    let mark = decimal.strip_prefix('0').unwrap().strip_suffix('1').unwrap();
    text.replace('.', mark)
}
