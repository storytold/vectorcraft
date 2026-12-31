use super::embedded_error::EmbeddedError;
use std::cell::Cell;

pub(super) fn decode_embedded_bounded(
    strdata: &str,
    remaining_bytes: u64,
    inflation_work: &Cell<u64>,
) -> std::result::Result<Vec<u8>, EmbeddedError> {
    craft_sbs::embedded::decode_bounded(strdata, crate::MAX_RESOURCE, remaining_bytes, inflation_work)
}
