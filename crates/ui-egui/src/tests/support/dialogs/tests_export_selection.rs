/// The last file written, as text.
fn last_text(written: &Written) -> String {
    String::from_utf8_lossy(&written.borrow().last().unwrap().1).into_owned()
}

/// The width and height in a PNG's header.
fn png_size(png: &[u8]) -> (u32, u32) {
    let n = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    (n(16), n(20))
}

/// Pick `path` in the next save panels.
fn picking(path: &str) {
    let picked = path.to_string();
    on_save(move |_| Some(picked.clone()));
}
