//! Font files read from a handle the caller opened and checked, so a file put at their path since
//! is not read.

use std::fs::File;

use super::PathBuf;

/// A font file open for reading. Its fonts are read from `file` or `fork`, never by its path.
#[derive(Debug)]
pub struct OpenedFont {
    /// The path the file was opened by.
    pub path: PathBuf,
    /// The open file.
    pub file: File,
    /// The open resource fork of a suitcase font, which holds its fonts.
    pub fork: Option<File>,
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::super::{Path, WantedFont, WantedFonts};
    use super::*;
    use crate::test_fonts::named_copy;

    fn write(path: &Path, family: &str) {
        std::fs::write(path, named_copy(false, (family, "Regular", "Version 1.000", "OpenedFont-Regular")).unwrap()).unwrap();
    }

    /// The names come from the open file, also once another file is at its path.
    #[test]
    fn an_open_font_is_read_from_its_handle() {
        let dir = std::env::temp_dir().join(format!("vc-opened-font-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (path, moved) = (dir.join("a.ttf"), dir.join("b.ttf"));
        write(&path, "Opened First Sans");
        let font = OpenedFont { path: path.clone(), file: File::open(&path).unwrap(), fork: None };
        std::fs::rename(&path, &moved).unwrap();
        write(&path, "Opened Second Sans");

        let provided = |family: &str| {
            let wanted = WantedFont { family: family.into(), style: "Regular".into(), installed: None };
            WantedFonts::new(&[wanted]).provided_by_opened(&font)
        };
        assert_eq!(provided("Opened First Sans"), [0]);
        assert!(provided("Opened Second Sans").is_empty());
        drop(font);
        let _ = std::fs::remove_dir_all(dir);
    }
}
