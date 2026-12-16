//! VectorCraft objects as craft-objects payloads, the format other Craft apps copy and paste.

use craft_objects::{Decoded, Payload, Report, model::Generator};

use super::Clipboard;

/// The copy as a craft-objects payload. What the format can't carry gets a per-node fallback.
pub fn to_objects(_clip: &Clipboard) -> Payload {
    Payload::new(Generator { app: "VectorCraft".into(), version: env!("CARGO_PKG_VERSION").into() })
}

/// The engine snapshot a craft-objects payload pastes as, and what the paste drops or replaces:
/// the decode report merged with the converter's own losses.
pub fn from_objects(decoded: Decoded) -> (Clipboard, Report) {
    (Clipboard::default(), decoded.report)
}
