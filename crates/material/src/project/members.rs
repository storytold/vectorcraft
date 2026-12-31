use super::{ProjectFiles, bad, detach_archive_member, resolve};
use crate::{Result, sbs};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

/// Neither a stale link nor a matching file outside the archive can turn a member into a disk read.
pub(super) struct Members<'a> {
    archive: &'a ProjectFiles,
    budget: &'a Cell<u64>,
    names: OnceCell<BTreeMap<&'a str, Option<&'a str>>>,
}

impl<'a> Members<'a> {
    pub(super) fn new(archive: &'a ProjectFiles, budget: &'a Cell<u64>) -> Self {
        Self { archive, budget, names: OnceCell::new() }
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

    pub(super) fn read(&self, file: &str, identity: &str) -> Result<sbs::SbsRead> {
        let content = self.archive.files.get(file).ok_or_else(|| bad(format!("Missing archived package `{file}`")))?;
        let omitted = RefCell::new(BTreeSet::new());
        let reader = |reference: &str| {
            let path = resolve(file, reference).ok()?;
            let member = self.find(&path, file)?;
            let bytes = self.archive.files.get(member)?;
            let Some(left) = self.budget.get().checked_sub(bytes.len() as u64) else {
                omitted.borrow_mut().insert(member);
                return None;
            };
            self.budget.set(left);
            Some(bytes.as_slice().to_vec())
        };
        let mut read = sbs::read_sbs(content.as_slice(), identity, &reader, self.budget)?;
        read.warnings.extend(omitted.into_inner().into_iter().map(|member| format!("The unpacked byte limit left out archive member `{member}`")));
        for resource in &mut read.pkg.resources {
            detach_archive_member(resource);
        }

        Ok(read)
    }
}
