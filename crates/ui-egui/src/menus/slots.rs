use super::{VectorcraftApp, io, slot_number};

/// What the ids of the commands for the user libraries and the saved perspective grid presets start with. The app runs higher
/// numbers of them than [`super::UI_COMMANDS`] lists.
const NUMBERED_PREFIXES: [&str; 5] = [
    crate::panels::swatches::USER_SLOT,
    crate::panels::graphic_styles::USER_SLOT,
    crate::panels::symbols::USER_SLOT,
    crate::panels::brushes::USER_SLOT,
    crate::dialogs::perspective_presets::SLOT,
];

/// The first command of the user libraries or the saved perspective grid presets that `id` is one of, such as
/// `window.userBrushLibrary1` for `window.userBrushLibrary11`; none for another command and for an id that does not end in a
/// [`slot_number`].
pub(super) fn first_slot(id: &str) -> Option<String> {
    if !NUMBERED_PREFIXES.iter().any(|&prefix| id.starts_with(prefix)) {
        return None;
    }
    let name = id.trim_end_matches(|c: char| c.is_ascii_digit());
    slot_number(&id[name.len()..]).map(|_| format!("{name}1"))
}

/// The active document's perspective grid (View → Perspective Grid toggles).
pub(super) fn perspective_grid(app: &VectorcraftApp) -> Option<vectorcraft_tools::distort::perspective::PerspectiveGrid> {
    app.session.active().map(|d| vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&d.doc))
}

/// File → Open Recent Files slots (Preferences → File Handling shows 0–30 of them).
pub(super) const RECENT_IDS: [&str; io::MAX_RECENT_FILES] = [
    "file.openRecent1",
    "file.openRecent2",
    "file.openRecent3",
    "file.openRecent4",
    "file.openRecent5",
    "file.openRecent6",
    "file.openRecent7",
    "file.openRecent8",
    "file.openRecent9",
    "file.openRecent10",
    "file.openRecent11",
    "file.openRecent12",
    "file.openRecent13",
    "file.openRecent14",
    "file.openRecent15",
    "file.openRecent16",
    "file.openRecent17",
    "file.openRecent18",
    "file.openRecent19",
    "file.openRecent20",
    "file.openRecent21",
    "file.openRecent22",
    "file.openRecent23",
    "file.openRecent24",
    "file.openRecent25",
    "file.openRecent26",
    "file.openRecent27",
    "file.openRecent28",
    "file.openRecent29",
    "file.openRecent30",
];

/// The saved selection a `select.recallN` slot names (none past the document's last).
pub(super) fn saved_selection_name(app: &VectorcraftApp, id: &str) -> Option<String> {
    let n = saved_selection_slot(id)?.checked_sub(1)?;
    app.session.active()?.doc.saved_selections.get(n).map(|x| x.name.clone())
}

/// The recent file a `file.openRecentN` slot names (none past the preference's count).
pub(super) fn recent_slot<'a>(app: &'a VectorcraftApp, id: &str) -> Option<&'a String> {
    let n = slot_number(id.strip_prefix("file.openRecent")?)?;
    io::recent_files(app).get(n.checked_sub(1)?)
}

/// May the request being served read recent file `path`? Under an automation read root (a control
/// client's request), a recent file outside the root is left out of `ui.menu.list` and
/// `file.recentFiles`, and its `file.openRecentN` slot answers as an empty one, as a listed script
/// outside the root is left out ([`crate::scripts_menu::readable`]).
pub(super) fn recent_readable(path: &str) -> bool {
    vectorcraft_engine::file_access::check_read(path).is_ok()
}

/// View → Perspective Grid → One/Two/Three Point Perspective: the saved-preset slots of each type.
pub(super) const PERSPECTIVE_SLOTS: [[&str; crate::dialogs::perspective_presets::SLOTS]; 3] = [
    [
        "ui.perspectiveUserPreset1.1",
        "ui.perspectiveUserPreset1.2",
        "ui.perspectiveUserPreset1.3",
        "ui.perspectiveUserPreset1.4",
        "ui.perspectiveUserPreset1.5",
    ],
    [
        "ui.perspectiveUserPreset2.1",
        "ui.perspectiveUserPreset2.2",
        "ui.perspectiveUserPreset2.3",
        "ui.perspectiveUserPreset2.4",
        "ui.perspectiveUserPreset2.5",
    ],
    [
        "ui.perspectiveUserPreset3.1",
        "ui.perspectiveUserPreset3.2",
        "ui.perspectiveUserPreset3.3",
        "ui.perspectiveUserPreset3.4",
        "ui.perspectiveUserPreset3.5",
    ],
];

/// Select → saved selections: the n-th saved selection of the active document.
pub(super) const SAVED_SELECTION_IDS: [&str; vectorcraft_engine::doc::SavedSelection::MAX] = [
    "select.recall1",
    "select.recall2",
    "select.recall3",
    "select.recall4",
    "select.recall5",
    "select.recall6",
    "select.recall7",
    "select.recall8",
    "select.recall9",
    "select.recall10",
    "select.recall11",
    "select.recall12",
    "select.recall13",
    "select.recall14",
    "select.recall15",
    "select.recall16",
    "select.recall17",
    "select.recall18",
    "select.recall19",
    "select.recall20",
    "select.recall21",
    "select.recall22",
    "select.recall23",
    "select.recall24",
    "select.recall25",
];

/// View → saved views: the n-th saved view of the active document.
pub(super) const SAVED_VIEW_IDS: [&str; vectorcraft_engine::doc::SavedView::MAX] = [
    "view.goto1",
    "view.goto2",
    "view.goto3",
    "view.goto4",
    "view.goto5",
    "view.goto6",
    "view.goto7",
    "view.goto8",
    "view.goto9",
    "view.goto10",
    "view.goto11",
    "view.goto12",
    "view.goto13",
    "view.goto14",
    "view.goto15",
    "view.goto16",
    "view.goto17",
    "view.goto18",
    "view.goto19",
    "view.goto20",
    "view.goto21",
    "view.goto22",
    "view.goto23",
    "view.goto24",
    "view.goto25",
];

/// The 1-based slot a `view.gotoN` id stands for.
pub(super) fn saved_view_slot(id: &str) -> Option<usize> {
    slot_number(id.strip_prefix("view.goto")?)
}

/// The saved view a `view.gotoN` slot names (none past the document's last).
pub(super) fn saved_view<'a>(app: &'a VectorcraftApp, id: &str) -> Option<&'a vectorcraft_engine::doc::SavedView> {
    app.session.active()?.doc.views.get(saved_view_slot(id)?.checked_sub(1)?)
}

/// The 1-based slot a `select.recallN` id stands for.
pub(super) fn saved_selection_slot(id: &str) -> Option<usize> {
    slot_number(id.strip_prefix("select.recall")?)
}

/// Type → Recent Fonts slots (Preferences › Type › Number of Recent Fonts shows up to 15).
pub(super) const RECENT_FONT_IDS: [&str; crate::MAX_RECENT_FONTS] = [
    "type.recentFont1",
    "type.recentFont2",
    "type.recentFont3",
    "type.recentFont4",
    "type.recentFont5",
    "type.recentFont6",
    "type.recentFont7",
    "type.recentFont8",
    "type.recentFont9",
    "type.recentFont10",
    "type.recentFont11",
    "type.recentFont12",
    "type.recentFont13",
    "type.recentFont14",
    "type.recentFont15",
];

/// The disabled row Type → Recent Fonts shows while no font has been used.
pub(crate) const NO_RECENT_FONTS: &str = "No Recent Fonts";

/// The recent font a `type.recentFontN` slot names (none past Preferences › Type › Number of Recent Fonts).
pub(super) fn recent_font_slot<'a>(app: &'a VectorcraftApp, id: &str) -> Option<&'a String> {
    let n = slot_number(id.strip_prefix("type.recentFont")?)?;
    app.recent_fonts().get(n.checked_sub(1)?)
}
