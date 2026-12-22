//! Font files read from a handle the caller opened and checked, so a file put at their path since
//! is not read (the fonts next to a document, [`FontDb::use_document_fonts`]).

use std::fs::File;

use super::{FontDb, PathBuf, UnloadedFile};

/// A font file open for reading. Its fonts are read from `file` or `fork`, never by its path.
#[derive(Debug)]
pub struct OpenedFont {
    /// The path the file was opened by, which its faces give as their file.
    pub path: PathBuf,
    /// The real path of the open file its fonts are read from, when the system names it.
    pub real: Option<PathBuf>,
    /// The open file.
    pub file: File,
    /// The open resource fork of a suitcase font, which holds its fonts.
    pub fork: Option<File>,
}

impl FontDb {
    /// [`FontDb::read_unloaded_file`] for an open file. The faces keep its real path
    /// ([`super::FontFace::real_path`]).
    pub fn read_opened_file(&self, font: &OpenedFont, max_len: u64) -> UnloadedFile {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Read before the bytes, as `read_unloaded_file` does.
            let len = font.fork.as_ref().unwrap_or(&font.file).metadata().ok().map(|m| m.len());
            let stamp = font.file.metadata().ok().and_then(|m| Some((len?, m.modified().ok())));
            let read = match &font.fork {
                Some(fork) => crate::suitcase::fonts_within(fork, max_len),
                None => super::installed::file_within(&font.file, max_len),
            };
            super::installed::unloaded(read, &font.path, font.real.as_deref(), stamp)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (font, max_len);
            UnloadedFile::default()
        }
    }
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

    /// The names and the faces come from the open file, also once another file is at its path.
    #[test]
    fn an_open_font_is_read_from_its_handle() {
        let dir = std::env::temp_dir().join(format!("vc-opened-font-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (path, moved) = (dir.join("a.ttf"), dir.join("b.ttf"));
        write(&path, "Opened First Sans");
        let font = OpenedFont { path: path.clone(), real: Some(moved.clone()), file: File::open(&path).unwrap(), fork: None };
        std::fs::rename(&path, &moved).unwrap();
        write(&path, "Opened Second Sans");

        let look = |family: &str| {
            let wanted = WantedFont { family: family.into(), style: "Regular".into(), installed: None };
            WantedFonts::new(&[wanted]).look_at_opened(&font)
        };
        let first = look("Opened First Sans");
        assert_eq!((first.fonts, first.readable, first.too_long), (vec![0], true, false));
        assert!(look("Opened Second Sans").fonts.is_empty());

        let db = FontDb::with_font_dirs(vec![]);
        let read = db.read_opened_file(&font, u64::MAX);
        assert_eq!(read.faces.iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), ["Opened First Sans"]);
        assert_eq!(read.bytes, std::fs::metadata(&moved).unwrap().len());
        assert_eq!((read.faces[0].path(), read.faces[0].real_path()), (Some(path.as_path()), Some(moved.as_path())));
        let short = db.read_opened_file(&font, read.bytes - 1);
        assert!(short.too_long && short.faces.is_empty());
        drop(font);
        let _ = std::fs::remove_dir_all(dir);
    }
}
