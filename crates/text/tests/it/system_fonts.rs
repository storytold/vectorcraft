//! A new session finds the installed system fonts by family name (#130). The test runs in a
//! process of its own, so the process-wide database starts fresh, as it does when the app starts.

use vectorcraft_text::{FontDb, system_font_dirs};

use crate::own_process::in_own_process;

#[test]
fn a_fresh_session_finds_installed_fonts_by_name() {
    if !in_own_process("system_fonts::a_fresh_session_finds_installed_fonts_by_name") {
        return;
    }
    let bundled = FontDb::with_font_dirs(vec![]).families();
    let probe = FontDb::with_font_dirs(system_font_dirs());
    probe.load_system_fonts();
    let installed = probe.families();
    let Some(family) = installed.iter().find(|f| !bundled.contains(f)) else {
        eprintln!("no system fonts installed: nothing to check");
        return;
    };
    // The first lookup in the session: nothing has scanned the font folders yet.
    let face = FontDb::global().face(family, "Regular").unwrap();
    assert_eq!(&face.family, family);
    assert!(FontDb::global().families().contains(family));
}
