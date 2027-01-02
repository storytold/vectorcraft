//! What tells a file from every other file that exists.

use std::fs::File;
use std::path::Path;

/// The volume that a file is on and its number there: the device and the inode, or on Windows the serial number of
/// the volume and the index of the file.
pub type FileId = (u64, u64);

/// The identity of the file at `path`, with links followed. `None` when there is no file, for a folder on Windows,
/// and when the file system does not number its files.
#[cfg(unix)]
pub fn file_id(path: &Path) -> Option<FileId> {
    std::fs::metadata(path).ok().map(|meta| numbers(&meta))
}

/// [`file_id`] of an open file.
#[cfg(unix)]
pub fn open_file_id(file: &File) -> Option<FileId> {
    file.metadata().ok().map(|meta| numbers(&meta))
}

#[cfg(unix)]
fn numbers(meta: &std::fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt as _;
    (meta.dev(), meta.ino())
}

/// The identity of the file at `path`, with links followed. `None` when there is no file, for a folder on Windows,
/// and when the file system does not number its files. The file is opened with no right to read or write, so one that
/// may not be read has an identity too.
#[cfg(windows)]
pub fn file_id(path: &Path) -> Option<FileId> {
    use std::os::windows::fs::OpenOptionsExt as _;
    open_file_id(&File::options().access_mode(0).open(path).ok()?)
}

/// [`file_id`] of an open file, or of a folder that is open.
#[cfg(windows)]
pub fn open_file_id(file: &File) -> Option<FileId> {
    let info = winapi_util::file::information(file).ok()?;
    indexed(info.volume_serial_number(), info.file_index())
}

/// The identity of the file with the index `index` on the volume with the serial number `volume`. A volume without
/// indexes gives 0 or the invalid index (all ones).
#[cfg(any(windows, all(test, unix)))]
fn indexed(volume: u64, index: u64) -> Option<FileId> {
    (!matches!(index, 0 | u64::MAX)).then_some((volume, index))
}

/// No identity: the browser has no files on disk.
#[cfg(not(any(unix, windows)))]
pub fn file_id(_: &Path) -> Option<FileId> {
    None
}

/// No identity: the browser has no files on disk.
#[cfg(not(any(unix, windows)))]
pub fn open_file_id(_: &File) -> Option<FileId> {
    None
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;

    #[test]
    fn a_volume_without_file_indexes_gives_no_identity() {
        let ids = [0, 1, u64::MAX - 1, u64::MAX].map(|index| indexed(7, index));
        assert_eq!(ids, [None, Some((7, 1)), Some((7, u64::MAX - 1)), None]);
    }

    #[test]
    fn a_file_keeps_its_identity_under_another_name_and_shares_it_with_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let [a, b, moved] = ["a", "b", "moved"].map(|name| dir.path().join(name));
        for path in [&a, &b] {
            std::fs::write(path, [7; 10]).unwrap();
        }
        let id = file_id(&a);
        assert!(id.is_some());
        assert_ne!(id, file_id(&b));
        let open = File::open(&a).unwrap();
        std::fs::rename(&a, &moved).unwrap();
        assert_eq!([file_id(&moved), open_file_id(&open)], [id; 2]);
        assert_eq!(file_id(&a), None);
        // The file that takes the name is another one.
        std::fs::rename(&b, &moved).unwrap();
        assert_ne!(file_id(&moved), id);
        assert_eq!(open_file_id(&open), id);
    }
}
