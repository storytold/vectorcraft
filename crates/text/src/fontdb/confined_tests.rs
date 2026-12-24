//! Fonts in a folder chosen by a confined caller ([`set_user_font_dirs_confined`]): a link put in
//! the folder after the scan gives no font from outside it, however the font is then read.

use std::os::unix::fs::symlink;

use super::super::FontDb;
use super::*;
use crate::{FileFontInfo, FileGlyph, FontTraits, build_file_font};

const FAMILY: &str = "Confined Swap";
/// The character only the test font covers.
const PRIVATE: char = '\u{E123}';

/// A folder of its own, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vc-confined-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The bundled Source Sans 3 Regular as `family`.
fn named(family: &str) -> Vec<u8> {
    crate::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", "ConfinedSwap-Regular")).unwrap()
}

/// A font of [`FAMILY`] that covers [`PRIVATE`].
fn private() -> Vec<u8> {
    use kurbo::Shape;
    let info = FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ..Default::default() };
    let glyph = FileGlyph { ch: PRIVATE, outline: kurbo::Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
    build_file_font(&info, &[glyph]).unwrap()
}

/// Which folder a link to a folder outside takes the place of, after the scan.
#[derive(Clone, Copy, Debug)]
enum Swapped {
    /// None: the font stays where the scan found it.
    Nothing,
    /// The subfolder that holds the font.
    Subfolder,
    /// The confined folder itself.
    Folder,
}

/// A database that has cataloged `font` as `picked/sub/Swap.ttf`, with `picked` its one font folder
/// and confined, after a link to a folder outside `picked` with the same font under the same name
/// took the place of what `swapped` says.
fn swapped(root: &TempDir, font: &[u8], swapped: Swapped) -> FontDb {
    let (picked, outside) = (root.0.join("picked"), root.0.join("outside"));
    for dir in [&picked, &outside] {
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/Swap.ttf"), font).unwrap();
    }
    let db = FontDb::with_font_dirs(vec![]);
    UserFontDirs { dirs: vec![picked.clone()], confined: true }.apply(&db.catalog);
    db.load_system_fonts();
    assert!(!db.catalog().styles(FAMILY).is_empty(), "the scan finds the font in the folder");
    let (at, to) = match swapped {
        Swapped::Nothing => return db,
        Swapped::Subfolder => (picked.join("sub"), outside.join("sub")),
        Swapped::Folder => (picked.clone(), outside),
    };
    std::fs::rename(&at, root.0.join("moved")).unwrap();
    symlink(to, &at).unwrap();
    assert!(picked.join("sub/Swap.ttf").is_file(), "the path now leads to the font outside");
    db
}

fn is_loaded(db: &FontDb) -> bool {
    db.loaded_faces().iter().any(|f| f.family == FAMILY)
}

#[test]
fn a_family_lookup_loads_no_font_from_outside_a_confined_folder() {
    for (swap, loads) in [(Swapped::Nothing, true), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("family-{swap:?}"));
        let db = swapped(&root, &named(FAMILY), swap);
        db.face(FAMILY, "Regular");
        assert_eq!(is_loaded(&db), loads, "{swap:?}");
    }
}

#[test]
fn the_search_for_a_character_loads_no_font_from_outside_a_confined_folder() {
    for (swap, loads) in [(Swapped::Nothing, true), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("character-{swap:?}"));
        let db = swapped(&root, &private(), swap);
        assert_eq!((db.system_fallback(PRIVATE), is_loaded(&db)), (loads, loads), "{swap:?}");
    }
}

#[test]
fn a_search_of_unloaded_faces_reads_no_font_from_outside_a_confined_folder() {
    for (swap, read) in [(Swapped::Nothing, true), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("unloaded-{swap:?}"));
        let font = named(FAMILY);
        let db = swapped(&root, &font, swap);
        let listed: Vec<_> = db.unloaded_installed_faces().into_iter().filter(|f| f.family == FAMILY).collect();
        assert_eq!(listed.len(), 1);
        let file = db.read_unloaded_faces(&listed, u64::MAX);
        let expected = if read { (1, font.len() as u64) } else { (0, 0) };
        assert_eq!((file.faces.len(), file.bytes), expected, "{swap:?}");
    }
}

/// The axis ranges read to match a face in CSS.
#[test]
fn a_font_outside_a_confined_folder_gives_no_axis_ranges() {
    for (swap, read) in [(Swapped::Nothing, true), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("axes-{swap:?}"));
        let font = crate::test_fonts::variable_font_named(FAMILY, "ConfinedSwap-Regular", "Version 1.000").unwrap();
        let db = swapped(&root, &font, swap);
        let face = db.catalog().styles(FAMILY).into_iter().find(|f| f.variable).unwrap();
        assert_eq!(!db.cataloged_axes(&face, u64::MAX).is_empty(), read, "{swap:?}");
    }
}

#[test]
fn the_font_menu_takes_no_traits_from_outside_a_confined_folder() {
    for (swap, read) in [(Swapped::Nothing, true), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("traits-{swap:?}"));
        let db = swapped(&root, &named(FAMILY), swap);
        assert_eq!(db.family_traits(FAMILY) != FontTraits::default(), read, "{swap:?}");
    }
}

/// A confined folder that doesn't exist when it is set is confined too: a link made in its place
/// gives no font.
#[test]
fn a_link_made_in_the_place_of_a_missing_confined_folder_gives_no_font() {
    let root = TempDir::new("missing");
    let (picked, outside) = (root.0.join("picked"), root.0.join("outside"));
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("Swap.ttf"), named(FAMILY)).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    UserFontDirs { dirs: vec![picked.clone()], confined: true }.apply(&db.catalog);
    symlink(&outside, &picked).unwrap();
    db.load_system_fonts();
    assert!(db.catalog().styles(FAMILY).is_empty());
    // A folder made there is read.
    std::fs::remove_file(&picked).unwrap();
    std::fs::create_dir(&picked).unwrap();
    std::fs::write(picked.join("Swap.ttf"), named(FAMILY)).unwrap();
    db.load_system_fonts();
    assert_eq!(db.catalog().styles(FAMILY).len(), 1);
}

/// A scan that runs while the font folders change reads neither the folders set before nor the ones
/// set now without their confinement.
#[test]
fn a_scan_during_a_change_of_the_font_folders_reads_no_confined_folder_unconfined() {
    let root = TempDir::new("change");
    let (picked, outside, other) = (root.0.join("picked"), root.0.join("outside"), root.0.join("other"));
    for (dir, family) in [(&picked, "Confined Inside"), (&outside, FAMILY), (&other, "Confined Other")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("Swap.ttf"), named(family)).unwrap();
    }
    symlink(&outside, picked.join("link")).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    let catalog = db.catalog();
    let confined = UserFontDirs { dirs: vec![picked], confined: true };
    let unconfined = UserFontDirs { dirs: vec![other], confined: false };
    for (set, family) in [(&unconfined, "Confined Other"), (&confined, "Confined Inside"), (&unconfined, "Confined Other")] {
        let mut scans = 0;
        set.apply_steps(catalog, |c| {
            c.rescan();
            assert!(c.styles(FAMILY).is_empty(), "scan {scans} of the change to {:?}", set.dirs);
            scans += 1;
        });
        assert_eq!(scans, 2);
        catalog.rescan();
        assert_eq!((catalog.styles(family).len(), catalog.styles(FAMILY).len()), (1, 0));
    }
}
