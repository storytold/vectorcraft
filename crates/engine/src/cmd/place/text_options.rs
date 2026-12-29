//! Text Import Options as `file.place` and `document.open` take them.

use serde_json::Value;
use vectorcraft_text_import::text::{CHARACTER_SETS, CharacterSet, TextOptions};

use super::super::{given, text_param};
use super::{Result, bad, switch_or};

/// The options in `p.text` for command `cmd`.
pub(super) fn parse(p: &Value, cmd: &str) -> Result<TextOptions> {
    let Some(t) = p.get("text") else { return Ok(TextOptions::default()) };
    if !t.is_object() {
        return Err(bad(cmd, "text must be {characterSet?, platform?, removeLineReturns?, removeParagraphReturns?, replaceSpaces?}"));
    }
    // The index of `text[key]` in `values`; 0 when it is omitted.
    let choice = |key: &str, values: &[&str]| -> Result<usize> {
        let Some(v) = text_param(t, key, cmd)? else { return Ok(0) };
        values.iter().position(|x| *x == v).ok_or_else(|| {
            let (last, rest) = values.split_last().map_or(("", &[][..]), |(last, rest)| (*last, rest));
            bad(cmd, format!("text.{key} `{v}`: use \"{}\" or \"{}\"", rest.join("\", \""), last))
        })
    };
    let spaces_to_tab = match given(t, "replaceSpaces") {
        None => None,
        Some(v) => {
            Some(v.as_u64().filter(|n| (2..=100).contains(n)).ok_or_else(|| bad(cmd, "text.replaceSpaces must be a whole number from 2 to 100"))?
                as usize)
        }
    };
    let set = choice("characterSet", &CHARACTER_SETS.map(|(name, _)| name))?;
    Ok(TextOptions {
        character_set: CHARACTER_SETS.get(set).map_or(CharacterSet::Unicode, |(_, s)| *s),
        mac: choice("platform", &["windows", "mac"])? == 1,
        remove_line_returns: switch_or(t, "removeLineReturns", false, cmd)?,
        remove_paragraph_returns: switch_or(t, "removeParagraphReturns", false, cmd)?,
        spaces_to_tab,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_parse_and_reject_bad_values() {
        let p = serde_json::json!({"text": {"characterSet": "ansi", "platform": "mac", "removeLineReturns": true, "replaceSpaces": 4}});
        let o = parse(&p, "file.place").unwrap();
        assert_eq!(
            o,
            TextOptions {
                character_set: CharacterSet::Ansi,
                mac: true,
                remove_line_returns: true,
                remove_paragraph_returns: false,
                spaces_to_tab: Some(4)
            }
        );
        for (name, set) in CHARACTER_SETS {
            let o = parse(&serde_json::json!({"text": {"characterSet": name}}), "file.place").unwrap();
            assert_eq!(o.character_set, set, "{name}");
        }
        assert_eq!(parse(&serde_json::json!({}), "file.place").unwrap(), TextOptions::default());
        for bad in [
            serde_json::json!({"text": 3}),
            serde_json::json!({"text": {"platform": "amiga"}}),
            serde_json::json!({"text": {"replaceSpaces": 1}}),
            serde_json::json!({"text": {"characterSet": 3}}),
            serde_json::json!({"text": {"platform": true}}),
            serde_json::json!({"text": {"removeLineReturns": "yes"}}),
            serde_json::json!({"text": {"removeParagraphReturns": 1}}),
            serde_json::json!({"text": {"characterSet": null}}),
        ] {
            assert!(parse(&bad, "file.place").is_err(), "{bad}");
        }
    }
}
