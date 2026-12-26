//! What the reader knows a legacy `.ai` file VectorCraft wrote by. The writer is
//! `vectorcraft-eps`'s `legacy_ai`.

/// The prolog's procedure set, as `%%DocumentSuppliedResources` names it: a file that has it is
/// read from its program when its layers are asked for ([`crate::import_with`]).
pub const PROCSET: &str = "VectorCraft_Legacy 1 0";
