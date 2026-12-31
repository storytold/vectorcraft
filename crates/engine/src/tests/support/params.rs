fn refusal(id: &str, params: serde_json::Value) -> String {
    match check_params(id, &params) {
        Err(EngineError::BadParams { cmd, msg }) if cmd == id => msg,
        other => panic!("{id} {params}: {other:?}"),
    }
}

/// The keys of `transparency.set` and `object.setProps`, sorted.
const TRANSPARENCY_KEYS: [(&str, &[&str]); 2] = [
    ("transparency.set", &["aligned", "blend", "id", "ids", "isolate", "item", "knockout", "knockoutShape", "meshPoints", "opacity", "target"]),
    ("object.setProps", &["blend", "data", "id", "ids", "isolate", "knockout", "knockoutShape", "locked", "name", "opacity", "visible"]),
];
