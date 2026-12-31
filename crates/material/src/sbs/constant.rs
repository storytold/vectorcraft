pub use craft_sbs::SBS_EXT;
pub(super) use craft_sbs::{MAX_XML_NODES, SELF_DEPENDENCY};

pub(super) const UPDATER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) const MAX_WARNINGS: usize = 600;

pub(super) const SELF_DEPENDENCY_UID: u64 = craft_sbs::FIRST_UID + 1;
pub(super) const NODE_HALF_SIZE: [f32; 2] = [50.0, 40.0];
