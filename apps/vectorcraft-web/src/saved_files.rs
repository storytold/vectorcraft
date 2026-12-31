//! What the page keeps of the app's saves (`api.rs`): `readFile` reads them back. A file the page has not
//! read is never dropped: a later save of its name renames it, and a save past the limits is refused.

/// Files kept in all, once the page has read some: the oldest read ones go first.
pub const MAX_SAVED: usize = 16;

/// Files kept that the page has not read.
pub const MAX_UNREAD: usize = 256;

/// Bytes kept in files that the page has not read. A larger file is still kept when no other is unread.
const MAX_UNREAD_BYTES: usize = 512 << 20;

/// The last component of a `/` or `\` path.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).unwrap_or(path)
}

/// A kept file.
struct SavedFile {
    name: String,
    bytes: Vec<u8>,
    /// Whether the page has read it.
    read: bool,
}

/// Files by name, newest last.
pub struct SavedFiles {
    files: Vec<SavedFile>,
    max_unread_bytes: usize,
}

impl Default for SavedFiles {
    fn default() -> Self {
        Self { files: Vec::new(), max_unread_bytes: MAX_UNREAD_BYTES }
    }
}

impl SavedFiles {
    /// Keep `bytes` under the last component of `path`. A file of that name goes when the page has read it or
    /// when it holds the same bytes; another one is renamed (`poster (1).png`). The store stays the same on error.
    pub fn keep(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let name = file_name(path);
        let replaced = |f: &SavedFile| f.name == name && (f.read || f.bytes == bytes);
        let (count, held) = self.files.iter().filter(|f| !f.read && !replaced(f)).fold((0, 0), |(n, sum), f| (n + 1, sum + f.bytes.len()));
        if count >= MAX_UNREAD || (count > 0 && held.saturating_add(bytes.len()) > self.max_unread_bytes) {
            return Err(format!(
                "{count} captured files have not been read: read them with vectorcraft.readFile before saving {name}, or export fewer files at once"
            ));
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(bytes.len()).map_err(|_| format!("there isn't enough memory to keep {name}"))?;
        copy.extend_from_slice(bytes);
        self.files.retain(|f| !replaced(f));
        if let Some(at) = self.files.iter().position(|f| f.name == name) {
            self.files[at].name = self.free_name(name);
        }
        self.files.push(SavedFile { name: name.to_string(), bytes: copy, read: false });
        self.trim(name);
        Ok(())
    }

    /// The first of `name (1)`, `name (2)`… that no kept file has, with the number before the extension.
    fn free_name(&self, name: &str) -> String {
        let (stem, dot, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem, ".", extension),
            _ => (name, "", ""),
        };
        let mut n = 1;
        loop {
            let free = format!("{stem} ({n}){dot}{extension}");
            if self.files.iter().all(|f| f.name != free) {
                return free;
            }
            n += 1;
        }
    }

    /// Drop the oldest read files past [`MAX_SAVED`], but not the one named `current`.
    fn trim(&mut self, current: &str) {
        let mut extra = self.files.len().saturating_sub(MAX_SAVED);
        self.files.retain(|f| {
            let goes = extra > 0 && f.read && f.name != current;
            extra -= usize::from(goes);
            !goes
        });
    }

    /// A kept file by its name, or by a path ending in it. A later save or read may drop it from then on.
    pub fn read(&mut self, name: &str) -> Option<&[u8]> {
        // A listed name can hold a separator (`odd/ (1)`).
        let wanted = if self.files.iter().any(|f| f.name == name) { name } else { file_name(name) };
        self.files.iter_mut().find(|f| f.name == wanted)?.read = true;
        self.trim(wanted);
        self.files.iter().find(|f| f.name == wanted).map(|f| f.bytes.as_slice())
    }

    /// `(name, size, read)` of each kept file, oldest first.
    pub fn list(&self) -> impl Iterator<Item = (&str, usize, bool)> {
        self.files.iter().map(|f| (f.name.as_str(), f.bytes.len(), f.read))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_file_is_replaced_and_reads_back_by_path() {
        let mut s = SavedFiles::default();
        s.keep("exports/poster.png", b"one").unwrap();
        assert_eq!(s.read("poster.png"), Some(&b"one"[..]));
        s.keep(r"C:\out\poster.png", b"two").unwrap();
        s.keep("notes.txt", b"three").unwrap();
        assert_eq!(s.list().collect::<Vec<_>>(), vec![("poster.png", 3, false), ("notes.txt", 5, false)]);
        assert_eq!(s.read("/exports/poster.png"), Some(&b"two"[..]));
        assert_eq!(s.list().collect::<Vec<_>>(), vec![("poster.png", 3, true), ("notes.txt", 5, false)]);
        assert_eq!(s.read("missing.png"), None);
    }

    /// Files of one name from several folders are all kept: the newest has the name, the unread ones before it a number.
    #[test]
    fn an_unread_file_is_renamed_by_a_save_of_its_name() {
        let mut s = SavedFiles::default();
        s.keep("1x/poster.png", b"one").unwrap();
        s.keep("2x/poster.png", b"two").unwrap();
        s.keep("4x/poster.png", b"four").unwrap();
        s.keep("again/poster.png", b"four").unwrap();
        assert_eq!(s.list().collect::<Vec<_>>(), vec![("poster (1).png", 3, false), ("poster (2).png", 3, false), ("poster.png", 4, false)]);
        assert_eq!(s.read("poster (1).png"), Some(&b"one"[..]));
        assert_eq!(s.read("poster (2).png"), Some(&b"two"[..]));
        assert_eq!(s.read("poster.png"), Some(&b"four"[..]));

        for bytes in [b"a", b"b"] {
            s.keep("LICENSE", bytes).unwrap();
            s.keep(".profile", bytes).unwrap();
        }
        assert_eq!(s.read("LICENSE (1)"), Some(&b"a"[..]));
        assert_eq!(s.read(".profile (1)"), Some(&b"a"[..]));
    }

    /// Every save that was accepted can be read back, also past the number of files kept in all.
    #[test]
    fn unread_files_stay_past_the_cap_and_the_oldest_read_ones_go() {
        let mut s = SavedFiles::default();
        for i in 0..=MAX_SAVED {
            let name = format!("f{i}.png");
            s.keep(&name, name.as_bytes()).unwrap();
        }
        assert_eq!(s.read("f0.png"), Some(&b"f0.png"[..]));
        assert_eq!(s.list().count(), MAX_SAVED + 1);
        assert_eq!(s.read("f2.png"), Some(&b"f2.png"[..]));
        assert_eq!(s.list().count(), MAX_SAVED);
        assert_eq!(s.read("f0.png"), None);
        s.keep("next.png", b"next").unwrap();
        assert_eq!(s.list().count(), MAX_SAVED);
        assert_eq!(s.read("f2.png"), None);
        assert_eq!(s.read("f1.png"), Some(&b"f1.png"[..]));
    }

    #[test]
    fn a_save_past_the_unread_limits_is_refused_and_drops_nothing() {
        let mut s = SavedFiles::default();
        for i in 0..MAX_UNREAD {
            s.keep(&format!("f{i}.png"), &[0]).unwrap();
        }
        let refused = s.keep("one-more.png", &[0]).unwrap_err();
        assert!(refused.contains("one-more.png"), "{refused}");
        assert_eq!(s.list().count(), MAX_UNREAD);
        s.keep("f1.png", &[0]).unwrap();
        assert_eq!(s.list().count(), MAX_UNREAD);
        assert!(s.keep("f1.png", &[1]).is_err());
        assert_eq!(s.list().count(), MAX_UNREAD);
        assert_eq!(s.list().find(|&(name, _, _)| name == "f1.png"), Some(("f1.png", 1, false)));
        assert_eq!(s.read("f0.png"), Some(&[0][..]));
        s.keep("one-more.png", &[0]).unwrap();

        let mut s = SavedFiles { max_unread_bytes: 4, ..Default::default() };
        s.keep("large.png", b"12345").unwrap();
        let refused = s.keep("small.png", b"1").unwrap_err();
        assert!(refused.contains("small.png"), "{refused}");
        assert_eq!(s.read("large.png"), Some(&b"12345"[..]));
        s.keep("small.png", b"1").unwrap();
        s.keep("fits.png", b"123").unwrap();
        assert_eq!(s.list().map(|(name, ..)| name).collect::<Vec<_>>(), ["large.png", "small.png", "fits.png"]);
    }

    #[test]
    fn a_trailing_separator_keeps_the_whole_name() {
        let mut s = SavedFiles::default();
        s.keep("odd/", b"x").unwrap();
        s.keep("odd/", b"y").unwrap();
        assert_eq!(s.read("odd/"), Some(&b"y"[..]));
        assert_eq!(s.read("odd/ (1)"), Some(&b"x"[..]));
    }
}
