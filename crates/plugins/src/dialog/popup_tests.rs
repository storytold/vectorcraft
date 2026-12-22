//! The optional popup presentation uses the existing parameter/widget metadata and validation path.
use crate::manifest::Manifest;
use serde_json::json;

/// Valid legacy controls remain readable; popup metadata round-trips only for usable numeric ranges.
#[test]
fn popup_slider_metadata_is_accepted_only_for_usable_numeric_ranges() {
    let legacy = Manifest::parse(
        br#"{"id":"legacy","name":"Legacy","kind":"filter","params":{
        "inline":{"type":"int","min":0,"max":10,"default":2,"widget":"slider"},
        "plain":{"type":"number","min":0,"max":100,"default":12.345}}}"#,
    )
    .unwrap();
    let (inline, plain) = (legacy.param("inline").unwrap(), legacy.param("plain").unwrap());
    assert_eq!(inline.ui.slider_range(&inline.spec), Some(0.0..=10.0));
    assert_eq!(plain.ui.slider_range(&plain.spec), None);

    let result = Manifest::parse(
        br#"{"id":"popup","name":"Popup","kind":"filter","api":5,"params":{
        "amount":{"type":"number","min":0,"max":100,"default":12.345,"widget":"popupSlider"},
        "count":{"type":"int","min":1,"max":20,"default":4,"widget":"popupSlider"}}}"#,
    );
    assert!(result.is_ok(), "valid floating popup slider metadata is admitted: {result:?}");
    let parsed = result.unwrap();
    for (name, bounds) in [("amount", 0.0..=100.0), ("count", 1.0..=20.0)] {
        let p = parsed.param(name).unwrap();
        assert_eq!(p.ui.slider_range(&p.spec), Some(bounds));
        assert_eq!(serde_json::to_value(&parsed).unwrap()["params"][name]["widget"], json!("popupSlider"));
    }
    assert_eq!(Manifest::parse(&serde_json::to_vec(&parsed).unwrap()).unwrap(), parsed);

    let mut too_old = serde_json::to_value(&parsed).unwrap();
    for api in 1..5 {
        too_old["api"] = json!(api);
        assert!(Manifest::parse(&serde_json::to_vec(&too_old).unwrap()).is_err(), "the popup contract is refused below its declared minimum: {api}");
    }

    let with = |param: &str| format!(r#"{{"id":"bad","name":"Bad","kind":"filter","api":5,"params":{{"p":{param}}}}}"#);
    for param in [
        r#"{"type":"bool","widget":"popupSlider"}"#,
        r#"{"type":"number","min":5,"max":5,"default":5,"widget":"popupSlider"}"#,
        r#"{"type":"number","min":10,"max":0,"default":2,"widget":"popupSlider"}"#,
        r#"{"type":"number","min":-1e308,"max":1e308,"default":0,"widget":"popupSlider"}"#,
        r#"{"type":"int","min":0,"max":9007199254740993,"widget":"popupSlider"}"#,
    ] {
        assert!(Manifest::parse(with(param).as_bytes()).is_err(), "an unusable popup range is refused: {param}");
    }
    let command = br#"{"id":"command","name":"Command","kind":"filter","api":5,"commands":[{"id":"go","label":"Go","params":{
        "amount":{"type":"number","min":0,"max":10,"default":2.25,"widget":"popupSlider"}}}]}"#;
    assert!(Manifest::parse(command).is_ok(), "command parameter dialogs accept the same presentation");
}
