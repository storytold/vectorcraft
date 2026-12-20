#![cfg_attr(not(test), no_main)]

#[cfg(test)]
use crate as vectorcraft_freehand;
#[cfg(not(test))]
use libfuzzer_sys::fuzz_target;

// Arbitrary bytes through the sniff and the whole reader, at the default safety limits.
#[cfg(not(test))]
fuzz_target!(|bytes: &[u8]| {
    let _ = exercise(bytes);
});

pub(crate) fn exercise(bytes: &[u8]) -> Result<vectorcraft_freehand::Document, vectorcraft_freehand::Error> {
    let _ = vectorcraft_freehand::is_freehand(bytes);
    let _ = vectorcraft_freehand::has_drawing_structure(bytes);
    let _ = vectorcraft_freehand::may_be_drawing(bytes);
    vectorcraft_freehand::read(bytes, vectorcraft_freehand::Limits::default())
}
