//! Builders of the preset files that `cases.rs` lists, each given the number of presets in the file.
//! Most take the file that a command writes of one saved preset, and repeat that preset.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"))
}

/// The file that `<commands>.export` writes of one preset, which `<commands>.save` saves from
/// `settings`, with `n` of it. `name` gives the name of each.
fn repeated(commands: &str, mut settings: Value, n: usize, name: impl Fn(usize) -> String) -> Vec<u8> {
    let mut s = Session::new();
    settings["name"] = json!("Preset");
    run(&mut s, &format!("{commands}.save"), settings);
    let written = run(&mut s, &format!("{commands}.export"), json!({}));
    let mut file: Value = serde_json::from_str(written["data"].as_str().unwrap()).unwrap();
    let mut preset = file["presets"][0].take();
    let presets = (0..n).map(|i| {
        preset["name"] = json!(name(i));
        preset.clone()
    });
    file["presets"] = presets.collect();
    file.to_string().into_bytes()
}

fn numbered(i: usize) -> String {
    format!("Preset {i}")
}

/// Builds a file with `n` flattener presets with different names.
pub fn flattener(n: usize) -> Vec<u8> {
    repeated("flattener.presets", json!({}), n, numbered)
}

/// Presets that all have one name, so that the reader numbers them.
pub fn flattener_of_one_name(n: usize) -> Vec<u8> {
    repeated("flattener.presets", json!({}), n, |_| "Preset".into())
}

/// Builds a file with `n` print presets with different names.
pub fn print(n: usize) -> Vec<u8> {
    repeated("print.presets", json!({}), n, numbered)
}

/// Builds a file with `n` PDF presets with different names.
pub fn pdf(n: usize) -> Vec<u8> {
    repeated("pdf.preset", json!({}), n, numbered)
}

/// Builds a file with `n` perspective presets with different names.
pub fn perspective(n: usize) -> Vec<u8> {
    repeated("perspective.presets", json!({}), n, numbered)
}

/// Builds a file with `n` screen export presets with different names.
pub fn screen_export(n: usize) -> Vec<u8> {
    let settings = json!({"settings": {"formats": [{"format": "png", "scale": 2}], "prefix": "a-"}});
    repeated("document.exportPresets", settings, n, numbered)
}

/// Builds a file with `n` image trace presets with different names.
pub fn trace(n: usize) -> Vec<u8> {
    repeated("imageTrace.presets", json!({}), n, numbered)
}

/// `n` composite fonts, each with a set of 4,000 characters of its own. A file has at most 4 MB.
pub fn composite_fonts(n: usize) -> Vec<u8> {
    let characters: String = ('\u{4e00}'..).take(4000).collect();
    let part = json!({"font": "Source Sans 3", "style": "Regular"});
    let font = |i| {
        let set = json!({"name": "Signs", "characters": characters, "font": "Source Sans 3"});
        json!({"name": format!("Composite {i}"), "parts": {"kanji": part}, "custom": [set]})
    };
    json!({"compositeFonts": (0..n).map(font).collect::<Value>()}).to_string().into_bytes()
}

/// `n` Mojikumi sets, each with a rule of its own.
pub fn mojikumi_sets(n: usize) -> Vec<u8> {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let set = |i: usize| {
        let spacing = json!({"minimum": 0, "desired": i, "maximum": 500, "priority": 1});
        json!({"name": format!("Set {i}"), "base": "none", "rules": {"closingBracket": {"openingBracket": spacing}}})
    };
    run(&mut s, "type.mojikumiSets.set", json!({"sets": (0..n).map(set).collect::<Value>()}));
    let written = run(&mut s, "type.mojikumiSets.export", json!({}));
    vectorcraft_format::base64_decode(written["dataBase64"].as_str().unwrap()).unwrap()
}
