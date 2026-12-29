File › Open no longer reads a drawing or Word file of more than 64 MB into memory whole because its inks were converted to RGB. When the reader of the file takes parts of it, the file stays on disk, and it is read from there again if the color settings change before the document opens. A file that was changed or removed by then keeps the colors it was last read with and opens with a warning. A file of up to 64 MB is still kept in memory for the second read.

Test: `a_large_file_whose_inks_became_rgb_is_not_held_whole` in `crates/engine/src/cmd/fileio/tests_drawinginks.rs`.
