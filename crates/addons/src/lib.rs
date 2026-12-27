//! The part of VectorCraft's built-in add-ons that needs no session: the geometry, pixels, checks and document edits
//! behind the `addon.*` commands and the cutting options of `object.stepAndRepeat`.
//!
//! `vectorcraft-engine` has the commands, which read their params, find the selected objects and record the undo step.
//! The add-on commands are in `crates/engine/src/cmd/addons`. The cutting bridges and contour modules serve
//! `object.stepAndRepeat`, which is defined in `crates/engine/src/cmd/stepandrepeat.rs`.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod arrange;
pub mod cleanup;
pub mod color;
pub mod cutting;
pub mod image;
pub mod packaging;
pub mod pathtools;
pub mod shapes;
#[cfg(any(test, feature = "test-access"))]
pub mod testing;
pub mod typetools;
