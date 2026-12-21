//! Fonts explicitly supplied to the browser session, through the picker or page API.

use std::sync::atomic::{AtomicUsize, Ordering};

const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;
const MAX_SESSION_BYTES: usize = 256 * 1024 * 1024;
static RETAINED_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Check the file size and supported extensions before copying a page API's byte array.
pub fn check(name: &str, size: usize) -> Result<(), String> {
    let supported = name.rsplit_once('.').is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc"));
    if !supported {
        return Err("Choose a TTF, OTF, TTC, or OTC font file.".into());
    }
    if size == 0 || size > MAX_FONT_BYTES {
        return Err("A font file must be between 1 byte and 64 MiB.".into());
    }
    if size > MAX_SESSION_BYTES.saturating_sub(RETAINED_BYTES.load(Ordering::Acquire)) {
        return Err("The session font byte limit has been reached.".into());
    }
    Ok(())
}

/// Register the supplied bytes in the document font database for this session.
pub fn add(name: &str, bytes: Vec<u8>) -> Result<usize, String> {
    check(name, bytes.len())?;
    let len = bytes.len();
    RETAINED_BYTES
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |retained| retained.checked_add(len).filter(|sum| *sum <= MAX_SESSION_BYTES))
        .map_err(|_| "The session font byte limit has been reached.")?;
    let added = vectorcraft_text::FontDb::global().add_session_font(bytes);
    if added == 0 {
        RETAINED_BYTES.fetch_sub(len, Ordering::AcqRel);
        return Err("The file contains no new readable font faces.".into());
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_font_limits_and_types() {
        for name in ["a.ttf", "a.OTF", "a.ttc", "a.otc"] {
            assert!(check(name, MAX_FONT_BYTES).is_ok());
        }
        assert!(check("a.svg", 1).is_err());
        assert!(check("a.ttf", 0).is_err());
        assert!(check("a.ttf", MAX_FONT_BYTES + 1).is_err());
    }

    #[test]
    fn a_supplied_font_is_available_and_duplicate_bytes_do_not_consume_the_budget() {
        if !crate::testing::in_own_process("session_fonts::tests::a_supplied_font_is_available_and_duplicate_bytes_do_not_consume_the_budget") {
            return;
        }
        let family = "Browser Session Test Sans";
        let bytes = vectorcraft_text::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", "BrowserSessionTestSans-Regular")).unwrap();
        let db = vectorcraft_text::FontDb::global();
        assert!(!db.has_family(family));
        let initial = RETAINED_BYTES.load(Ordering::Acquire);
        assert_eq!(add("session.ttf", bytes.clone()).unwrap(), 1);
        assert!(db.has_family(family));
        assert!(db.catalog().families().iter().any(|name| name == family));
        assert_eq!(RETAINED_BYTES.load(Ordering::Acquire), initial + bytes.len());
        assert!(add("session.ttf", bytes.clone()).is_err());
        assert!(add("invalid.ttf", vec![1, 2, 3]).is_err());
        assert_eq!(RETAINED_BYTES.load(Ordering::Acquire), initial + bytes.len());
    }

    #[test]
    fn browser_picker_registers_a_font_without_opening_a_document() {
        if !crate::testing::in_own_process("session_fonts::tests::browser_picker_registers_a_font_without_opening_a_document") {
            return;
        }
        let family = "Browser Picker Test Sans";
        let bytes = vectorcraft_text::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", "BrowserPickerTestSans-Regular")).unwrap();
        let mut app = crate::VectorcraftApp::new(
            vectorcraft_engine::Session::new(),
            crate::Services { download: Some(Box::new(|_, _| Ok(()))), ..Default::default() },
        );
        let picker = crate::tests::picks::scripted_browser(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        app.run("type.addSessionFonts", serde_json::json!({})).unwrap();
        assert_eq!(picker.requests().last().unwrap().kind, craft::host::PickKind::OpenMany);
        picker.answer_contents(&[("picked.ttf", &bytes)]);
        crate::tests::picks::poll(&mut app, &ctx);
        assert!(vectorcraft_text::FontDb::global().catalog().families().iter().any(|name| name == family));
        assert!(app.session.documents().is_empty());
        assert!(app.ui.status.contains("font face added"));
    }
}
