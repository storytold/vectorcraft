include!("tests_psdlayers_readers.rs");

/// Bottom, a pass-through group of a multiply layer at 50 % and a hidden layer, a screen group, and
/// a layer at 40 % fill opacity.
fn stack() -> Vec<L> {
    let mut fill = layer("Faded", [1, 1, 3, 3], [0, 0, 255, 255]);
    fill.blocks.push((*b"iOpa", vec![102]));
    vec![
        layer("Bottom", [0, 0, 8, 8], [255, 0, 0, 255]),
        group_end(),
        L { blend: b"mul ", opacity: 128, ..layer("Inner A", [0, 0, 4, 4], [0, 255, 0, 255]) },
        L { hidden: true, ..layer("Inner B", [4, 4, 8, 8], [0, 0, 255, 255]) },
        group("Folder", b"pass"),
        group_end(),
        layer("Lit", [2, 2, 6, 6], [10, 20, 30, 128]),
        group("Screens", b"scrn"),
        fill,
    ]
}
