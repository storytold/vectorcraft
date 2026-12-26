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
    UserFontDirs::new(vec![picked.clone()], true).apply(&db.catalog);
    db.load_system_fonts();
    assert!(!db.catalog().styles(FAMILY).is_empty(), "the scan finds the font in the folder");
    swap(root, swapped);
    assert!(picked.join("sub/Swap.ttf").is_file(), "the path leads to a font, outside after a swap");
    db
}

/// Has a link to the same place in `root/outside` take the place of what `swapped` says in
/// `root/picked`.
fn swap(root: &TempDir, swapped: Swapped) {
    let (picked, outside) = (root.0.join("picked"), root.0.join("outside"));
    let (at, to) = match swapped {
        Swapped::Nothing => return,
        Swapped::Subfolder => (picked.join("sub"), outside.join("sub")),
        Swapped::Folder => (picked, outside),
    };
    std::fs::rename(&at, root.0.join("moved")).unwrap();
    symlink(to, &at).unwrap();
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
    UserFontDirs::new(vec![picked.clone()], true).apply(&db.catalog);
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

/// Font folders in force again after a later one was taken back ([`take_back_user_font_dirs`]) are handed to
/// the catalog without a confined one whose place a link took meanwhile, and with one that is where it was. Ordinary folders are not
/// looked up.
#[test]
fn a_confined_folder_put_back_is_left_out_once_it_is_elsewhere() {
    for (swapped, kept) in [(Swapped::Nothing, true), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("put-back-{swapped:?}"));
        let (picked, missing) = (root.0.join("picked"), root.0.join("missing"));
        for dir in [&picked, &root.0.join("outside")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let confined = UserFontDirs::new(vec![picked.clone(), missing.clone()], true);
        let ordinary = UserFontDirs::new(vec![picked.clone()], false);
        swap(&root, swapped);
        let back = confined.still_there();
        let expected = if kept { vec![picked.clone(), missing] } else { vec![missing] };
        assert_eq!((&back.dirs, back.confined), (&expected, true), "{swapped:?}");
        assert_eq!((back.real.len(), back.place.len()), (expected.len(), expected.len()), "{swapped:?}");
        assert_eq!(ordinary.still_there().dirs, [picked], "{swapped:?}");
    }
}

/// A link that takes the place of a confined folder after the folder was found, and before the
/// catalog finds where it is, gives no font from where the link leads. The other confined folder is
/// still read.
#[test]
fn a_link_put_in_the_place_of_a_confined_folder_while_it_is_set_gives_no_font() {
    let root = TempDir::new("while-set");
    let (picked, outside, other) = (root.0.join("picked"), root.0.join("outside"), root.0.join("other"));
    for (dir, family) in [(&picked, "Confined Inside"), (&outside, FAMILY), (&other, "Confined Other")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("Swap.ttf"), named(family)).unwrap();
    }
    let db = FontDb::with_font_dirs(vec![]);
    let catalog = db.catalog();
    let user = UserFontDirs::new(vec![picked.clone(), other], true);
    let mut steps = 0;
    user.apply_steps(catalog, |_| {
        if steps == 0 {
            swap(&root, Swapped::Folder);
        }
        steps += 1;
    });
    assert!(picked.join("Swap.ttf").is_file(), "the path leads to the font outside");
    catalog.rescan();
    let listed = [FAMILY, "Confined Inside", "Confined Other"].map(|family| catalog.styles(family).len());
    assert_eq!(listed, [0, 0, 1]);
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
    let confined = UserFontDirs::new(vec![picked], true);
    let unconfined = UserFontDirs::new(vec![other], false);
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

/// The search for installed Type 1 fonts, which names them in a note when a file is opened, reads
/// none from outside a confined folder either: not through a link put in the place of the folder
/// after the folder was set, nor through one in the place of a subfolder, which the search doesn't
/// follow anywhere inside the font folders.
#[test]
fn the_type1_search_reads_no_font_from_outside_a_confined_folder() {
    // Other systems than Linux, Android and Apple's read no Type 1 file in a confined folder.
    let reads = cfg!(any(target_os = "linux", target_os = "android", target_vendor = "apple"));
    for (swapped, read) in [(Swapped::Nothing, reads), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
        let root = TempDir::new(&format!("type1-{swapped:?}"));
        let (picked, outside) = (root.0.join("picked"), root.0.join("outside"));
        for dir in [&picked, &outside] {
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            std::fs::write(dir.join("sub/Swap.pfb"), super::super::type1::type1_font("ConfinedSwap-Bold", "", "", true)).unwrap();
        }
        let user = UserFontDirs::new(vec![picked], true);
        swap(&root, swapped);
        let fonts = super::super::type1::installed_type1_fonts(&user.type1_roots());
        assert_eq!(fonts.iter().any(|f| f.postscript == "ConfinedSwap-Bold"), read, "{swapped:?}");
    }
}

/// A confined folder that is also one of the platform's font folders (`~/.fonts`), or holds one,
/// keeps its confinement in the Type 1 search, which lists it twice, also when the platform spells
/// the path through a link to a folder above it, lists a link to a folder in it or a folder below a
/// link to it (`mid/sub`), spells it with a `..` after a link that leads elsewhere, and when the
/// folder was given as a link (`given`, to `picked`) that the platform reaches through another
/// path: a link put in the place of the folder or of that folder gives no font from outside.
#[test]
fn a_platform_font_folder_in_a_confined_folder_stays_confined_for_the_type1_search() {
    let reads = cfg!(any(target_os = "linux", target_os = "android", target_vendor = "apple"));
    let cases = [
        ("picked", &["picked", "picked/sub", "alias/picked/sub", "link", "mid/sub", "deep/l/../picked/sub"][..]),
        ("given", &["alias/given", "alias/given/sub"][..]),
    ];
    for (folder, platforms) in cases {
        for platform in platforms {
            for (swapped, read) in [(Swapped::Nothing, reads), (Swapped::Subfolder, false), (Swapped::Folder, false)] {
                let root = TempDir::new(&format!("type1-platform-{folder}-{}-{swapped:?}", platform.replace('/', "-")));
                let (picked, outside) = (root.0.join("picked"), root.0.join("outside"));
                for dir in [&picked, &outside] {
                    std::fs::create_dir_all(dir.join("sub")).unwrap();
                    std::fs::write(dir.join("sub/Swap.pfb"), super::super::type1::type1_font("ConfinedSwap-Bold", "", "", true)).unwrap();
                }
                symlink(&root.0, root.0.join("alias")).unwrap();
                symlink(root.0.join("picked/sub"), root.0.join("link")).unwrap();
                symlink(&picked, root.0.join("given")).unwrap();
                symlink(&picked, root.0.join("mid")).unwrap();
                std::fs::create_dir(root.0.join("deep")).unwrap();
                symlink(&outside, root.0.join("deep/l")).unwrap();
                let user = UserFontDirs::new(vec![root.0.join(folder)], true);
                swap(&root, swapped);
                let roots = type1_roots_of(vec![root.0.join(platform)], None, &user);
                let fonts = super::super::type1::installed_type1_fonts(&roots);
                assert_eq!(fonts.iter().any(|f| f.postscript == "ConfinedSwap-Bold"), read, "{folder} {platform} {swapped:?}");
            }
        }
    }
}

/// The Type 1 search reads VectorCraft's own Fonts folder and the user's folders before the
/// platform's, so a large platform tree can't use up its limits before them.
#[test]
fn the_type1_search_reads_the_app_and_user_folders_first() {
    let (app, user, platform) = (PathBuf::from("/app/Fonts"), PathBuf::from("/user/fonts"), PathBuf::from("/usr/share/fonts"));
    let roots = type1_roots_of(vec![platform.clone()], Some(app.clone()), &UserFontDirs::new(vec![user.clone()], false));
    assert_eq!(roots.into_iter().map(|(path, _)| path).collect::<Vec<_>>(), [app, user, platform]);
}
