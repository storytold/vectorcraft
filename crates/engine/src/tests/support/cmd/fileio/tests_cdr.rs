include!("tests_cdr_readers.rs");

fn unreachable_in_test() -> ! {
    panic!("the match above already checked the shape")
}

/// The live rectangle of `doc` that is 100 pt wide, with its node.
fn sample_rect(doc: &vectorcraft_doc::Document) -> Node {
    paths(doc)
        .into_iter()
        .find(|n| matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Rectangle { w, .. } if (w - 100.0).abs() < 0.1)))
        .unwrap_or_else(|| panic!("no live rectangle"))
}
