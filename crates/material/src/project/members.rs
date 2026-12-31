use super::{ProjectFiles, bad, detach_archive_member, resolve};
use crate::{Result, sbs};
use std::{cell::OnceCell, collections::BTreeMap};

/// Neither a stale link nor a matching file outside the archive can turn a member into a disk read.
pub(super) struct Members<'a> {
    archive: &'a ProjectFiles,
    linked: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    names: OnceCell<BTreeMap<&'a str, Option<&'a str>>>,
}

impl<'a> Members<'a> {
    pub(super) fn new(archive: &'a ProjectFiles, linked: &'a dyn Fn(&str) -> Option<Vec<u8>>) -> Self {
        Self { archive, linked, names: OnceCell::new() }
    }

    /// Use the exact validated path first. Index leaf names only after a miss
    pub(super) fn find(&self, path: &str, owner: &str) -> Option<&'a str> {
        if let Some((file, _)) = self.archive.files.get_key_value(path) {
            return Some(file);
        }

        let names = self.names.get_or_init(|| {
            let mut names = BTreeMap::new();
            for file in self.archive.files.keys().filter(|file| **file != self.archive.entry) {
                if let Some(name) = file.rsplit('/').next() {
                    names.entry(name).and_modify(|candidate| *candidate = None).or_insert(Some(file.as_str()));
                }
            }
            names
        });
        names.get(path.rsplit('/').next()?).copied().flatten().filter(|&file| file != owner)
    }

    pub(super) fn read(&self, file: &str, identity: &str, document: Option<&sbs::SbsDocument<'_>>) -> Result<sbs::SbsRead> {
        let content = self.archive.files.get(file).ok_or_else(|| bad(format!("Missing archived package `{file}`")))?;
        let reader = |reference: &str| {
            if reference.starts_with("sbs://") {
                return (self.linked)(reference);
            }

            let path = resolve(file, reference).ok()?;
            let member = self.find(&path, file)?;
            self.archive.files.get(member).map(|bytes| bytes.as_slice().to_vec())
        };
        let mut read = match document {
            Some(document) => document.read(identity, &reader)?,
            None => sbs::read_sbs(content.as_slice(), file, &reader)?,
        };
        for resource in &mut read.pkg.resources {
            detach_archive_member(resource);
        }

        Ok(read)
    }
}
