use vectorcraft_engine::cmd::{Location, ParamsPlace};

mod tests {
    use super::*;

    /// A key keeps the meaning its command gives it at every depth: a call (`{command, params}`) and a
    /// recorded step (`[command id, params]`) carry their command's exceptions down, and a custom
    /// arrowhead's outline is part of the document only at its own place in `stroke.set`.
    #[test]
    fn a_params_place_follows_its_command() {
        use serde_json::json;
        let at = |place: ParamsPlace, keys: &[&str]| {
            let mut place = place;
            let mut location = None;
            for k in keys {
                (place, location) = place.member(k, None);
            }
            location
        };
        assert_eq!(at(ParamsPlace::of("text.createInPath"), &["path"]), None);
        assert_eq!(at(ParamsPlace::of("text.createInPath"), &["options", "path"]), Some(Location::File));
        assert_eq!(at(ParamsPlace::of("stroke.set"), &["endArrow", "Custom", "path"]), None);
        assert_eq!(at(ParamsPlace::of("stroke.set"), &["endArrow", "Custom", "file"]), Some(Location::File));
        assert_eq!(at(ParamsPlace::of("no.such.command"), &["path"]), Some(Location::File));
        assert_eq!(at(ParamsPlace::top(None), &["destinationFolder"]), Some(Location::Folder));
        let call = json!({"command": "text.createInPath", "params": {"path": [[0, 0]]}});
        let carried = call.as_object().and_then(ParamsPlace::carried);
        let (inner, location) = ParamsPlace::of("command.batch").member("params", carried);
        assert_eq!(location, None);
        assert_eq!(inner.member("path", None).1, None);
        assert_eq!(ParamsPlace::carried(&serde_json::Map::new()).map(|_| ()), None);
        let unknown = json!({"command": "no.such.command", "params": {}});
        assert!(unknown.as_object().and_then(ParamsPlace::carried).is_none());
        let step = [json!("text.createInPath"), json!({"path": [[0, 0]]})];
        let place = ParamsPlace::top(None).item(1, ParamsPlace::step(&step));
        assert_eq!(place.member("path", None).1, None);
        assert_eq!(ParamsPlace::top(None).item(0, ParamsPlace::step(&step)).member("path", None).1, Some(Location::File));
        assert!(ParamsPlace::step(&[json!("text.createInPath")]).is_none());
    }

    /// The members of `xrefPaths` name files whatever the references are called, also a reference named
    /// as a folder key or `params`, and the keys next to `xrefPaths` keep their own meaning.
    #[test]
    fn members_of_xref_paths_name_files() {
        use serde_json::json;
        let (dxf, location) = ParamsPlace::of("document.open").member("dxf", None);
        assert_eq!(location, None);
        assert_eq!(dxf.member("Plan", None).1, None);
        let (files, location) = dxf.member("xrefPaths", None);
        assert_eq!(location, Some(Location::File));
        assert!(files.holds_named_files() && !dxf.holds_named_files());
        assert!(files.holds_names() && !dxf.holds_names());
        assert!(ParamsPlace::of("dataset.set").member("values", None).0.holds_names());
        assert_eq!(files.member("Plan", None).1, Some(Location::File));
        assert_eq!(files.member("folder", None).1, Some(Location::File));
        let call = json!({"command": "text.createInPath", "params": "plan.dxf"});
        let carried = call.as_object().and_then(ParamsPlace::carried);
        assert!(carried.is_some());
        assert_eq!(files.member("params", carried).1, Some(Location::File));
        let step = [json!("text.createInPath"), json!({"path": "plan.dxf"})];
        assert_eq!(files.item(1, ParamsPlace::step(&step)).member("path", None).1, Some(Location::File));
        // A data set's values are names and text, also under this key.
        let (values, _) = ParamsPlace::of("dataset.set").member("values", None);
        assert_eq!(values.member("xrefPaths", None).0.member("Plan", None).1, None);
    }
}
