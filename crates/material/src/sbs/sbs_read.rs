use materialcraft_core::Package;

#[derive(Debug)]
pub(crate) struct SbsRead {
    pub(crate) pkg: Package,
    pub(crate) warnings: Vec<String>,
}
