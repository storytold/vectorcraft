use super::{ProjectFiles, bad, resolve};
use crate::Result;
use materialcraft_core::ResourceBytes;
use std::collections::{BTreeMap, BTreeSet};

const MAX_ENTRIES: u64 = 100_000;
const MAX_ENTRY_BYTES: u64 = 256 << 20;

/// Validated member names with bounded, on-demand reads from the package ZIP.
pub(crate) struct ProjectArchive<'a> {
    archive: craft_zip::Archive<'a>,
    entry: String,
    members: BTreeMap<String, usize>,
}

impl<'a> ProjectArchive<'a> {
    pub(crate) fn open(bytes: &'a [u8], max_total_bytes: u64) -> Result<Self> {
        let mut archive =
            craft_zip::Archive::open(bytes, craft_zip::Limits { max_entries: MAX_ENTRIES, max_total_bytes }).map_err(|error| bad(error.to_string()))?;
        if archive.has_duplicate_names() {
            return Err(bad("Invalid or duplicate archive entry"));
        }

        let mut members = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut entry = None;
        for index in 0..archive.len() {
            let name = archive.entry_name(index).map_err(|error| bad(error.to_string()))?.ok_or_else(|| bad("Missing archive entry"))?;
            let path = name.trim_end_matches('/');
            let lowercase = path.to_ascii_lowercase();
            let root_sbs = !path.contains('/') && lowercase.ends_with(".sbs");
            if path.is_empty()
                || path.contains('\\')
                || resolve("", path)? != path
                || !seen.insert(lowercase)
                || archive.entry_is_symlink(index).map_err(|error| bad(error.to_string()))? == Some(true)
            {
                return Err(bad(format!("Invalid or duplicate archive entry `{name}`")));
            }

            if archive.entry_is_dir(index).map_err(|error| bad(error.to_string()))? == Some(true) {
                continue;
            }

            if root_sbs && entry.replace(name.clone()).is_some() {
                return Err(bad("A MaterialCraft archive must contain exactly one SBS file at its root"));
            }

            members.insert(name, index);
        }

        let entry = entry.ok_or_else(|| bad("A MaterialCraft archive must contain exactly one SBS file at its root"))?;
        Ok(Self { archive, entry, members })
    }

    pub(crate) fn root_xml(&mut self, max_bytes: u64) -> Result<Vec<u8>> {
        let index = self.members.get(&self.entry).copied().ok_or_else(|| bad("Missing SBS entry"))?;
        read_member(&mut self.archive, index, max_bytes)
    }

    pub(crate) fn read_root_resource(&mut self, reference: &str, max_bytes: u64) -> Result<Option<Vec<u8>>> {
        let path = resolve(&self.entry, reference)?;
        self.members.get(&path).map(|&index| read_member(&mut self.archive, index, max_bytes)).transpose()
    }

    pub(super) fn unpack(mut self) -> Result<ProjectFiles> {
        let mut files = BTreeMap::new();
        for (name, index) in self.members {
            let bytes = read_member(&mut self.archive, index, MAX_ENTRY_BYTES)?;
            files.insert(name, ResourceBytes::new(bytes));
        }

        Ok(ProjectFiles { entry: self.entry, files, sidecars: BTreeMap::new() })
    }
}

fn read_member(archive: &mut craft_zip::Archive<'_>, index: usize, max_bytes: u64) -> Result<Vec<u8>> {
    archive.read_index(index, max_bytes.min(MAX_ENTRY_BYTES)).map_err(|error| bad(error.to_string()))?.ok_or_else(|| bad("Missing archive entry"))
}
