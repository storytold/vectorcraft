//! VectorCraft objects as craft-objects payloads, the format other Craft apps copy and paste.
//!
//! Copy ([`to_objects`]) writes the objects in source page points (the source artboard's top-left
//! at the origin) with no transforms, as VectorCraft holds them. What the format's core can't
//! carry (effects, brushes, width profiles, opacity masks, patterns, live objects, ...) is listed
//! in the node's `requires` under a VectorCraft name no reader knows, so every reader draws the
//! node's fallback: the node expanded as Object › Expand expands it, or, where that still holds
//! something the core can't carry, a rendered PNG.
//!
//! Paste ([`from_objects`]) bakes each node's transform into its geometry (VectorCraft has no
//! per-node transform; images keep theirs) and returns a [`Clipboard`] the existing paste path
//! takes as it takes a same-app copy.

mod read;
mod text;
mod write;

#[cfg(test)]
mod tests;

use craft_objects::{Decoded, Payload, Report};

use super::Clipboard;

/// The copy as a craft-objects payload. What the format can't carry gets a per-node fallback.
pub fn to_objects(clip: &Clipboard) -> Payload {
    write::Writer::new(clip).payload()
}

/// The engine snapshot a craft-objects payload pastes as, and what the paste drops or replaces:
/// the decode report merged with the converter's own losses.
pub fn from_objects(decoded: Decoded) -> (Clipboard, Report) {
    read::read(decoded)
}
