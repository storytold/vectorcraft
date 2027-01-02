use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{BezPath, PathData};
use serde_json::{Value, json};
use vectorcraft_doc::{ARTBOARD_GAP, Document};

pub(crate) use vectorcraft_engine::font_export::*;

mod tests {
    use super::*;
    use vectorcraft_doc::MAX_COORD;

    #[test]
    fn assignment_checks_new_mapping_even_when_name_is_unchanged() -> crate::Result<()> {
        let mut doc = Document::new(200., 10.);
        doc.artboards[0].name = "B".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "sequence": "A", "autoSpace": true}))?;
        let command = "document.assignFontGlyphs";
        let mut args = json!({"indices": [0], "characters": "B", "useArtboardNames": true, "autoSpace": false});
        assert!(session.execute(command, &args).is_err());
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "A");
        args["autoSpace"] = true.into();
        let result = session.execute(command, &args)?;
        assert_eq!(result["changed"], true);
        assert_eq!(result["renamed"], json!([]));
        Ok(())
    }

    #[test]
    fn assignment_saves_fitted_spacing_with_the_repaired_mapping() -> crate::Result<()> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(200., 100.), None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "sequence": "A"}))?;
        session.edit("Resize glyph artboard", |doc, _| {
            doc.artboards[0].rect.y1 = doc.artboards[0].rect.y0 + 10.;
            Ok(())
        })?;
        let args = json!({"indices": [0], "characters": "B", "useArtboardNames": true, "autoSpace": true});
        let result = session.execute("document.assignFontGlyphs", &args)?;
        assert_eq!(result["changed"], true);
        assert_eq!(result["uncheckedGlyphs"], "B");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0042");
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], false);
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "A");
        Ok(())
    }

    #[test]
    fn assignment_saves_fixed_spacing_after_checking_every_advance() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let mut wide = doc.artboards[0].clone();
        wide.id = 2;
        wide.name = "W".into();
        wide.rect = Rect::new(640., 0., 20_640., 1000.);
        doc.artboards.push(wide);
        let mut spare = doc.artboards[0].clone();
        spare.id = 3;
        spare.name = "Spare".into();
        spare.rect = Rect::new(20_680., 0., 21_280., 1000.);
        doc.artboards.push(spare);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "autoSpace": true}))?;
        let command = "document.assignFontGlyphs";
        let fixed = json!({"indices": [2], "characters": "B", "autoSpace": false});
        let error = session.execute(command, &fixed).unwrap_err().to_string();
        assert!(error.contains("out-of-range advance"), "{error}");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        session.edit("Narrow glyph artboard", |doc, _| {
            doc.artboards[1].rect.x1 = 1240.;
            Ok(())
        })?;
        assert_eq!(session.execute(command, &fixed)?["changed"], true);
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], false);
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[2].name, "Spare");
        Ok(())
    }

    #[test]
    fn assignment_skips_fixed_advance_checks_for_custom_metrics() -> crate::Result<()> {
        let mut doc = Document::new(20_000., 1000.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let metrics = json!({"glyphMetrics": {"B": {"advance": 600, "leftBearing": 0}}});
        let args = json!({"indices": [0], "characters": "B"});
        assert!(session.execute("document.assignFontGlyphs", &args).is_err());
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "sequence": "B", "features": metrics}))?;
        let args = json!({"indices": [0], "characters": "B", "useArtboardNames": true});
        assert_eq!(session.execute("document.assignFontGlyphs", &args)?["changed"], true);
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0042");
        Ok(())
    }

    #[test]
    fn assign_font_glyphs_checks_collisions_and_renames_in_one_step() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "First".into();
        for (id, name) in [(2, "A"), (3, "Third")] {
            let mut board = doc.artboards[0].clone();
            board.id = id;
            board.name = name.into();
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let cmd = "document.assignFontGlyphs";
        for invalid in [
            json!({"indices": [0], "characters": "A"}),
            json!({"indices": [0, 2], "characters": "ZZ"}),
            json!({"indices": [0, 0], "characters": "BC"}),
            json!({"indices": [], "characters": ""}),
            json!({"indices": [3], "characters": "B"}),
            json!({"indices": [0], "characters": " "}),
            json!({"indices": [0], "characters": "B", "autoSpace": "yes"}),
            json!({"indices": [0], "characters": "B", "extra": true}),
        ] {
            assert!(session.execute(cmd, &invalid).is_err(), "{invalid}");
        }
        let args = json!({"indices": [2, 0], "characters": "B🖋"});
        assert_eq!(session.execute(cmd, &args)?["renamed"], json!([0, 2]));
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0042");
        assert_eq!(session.doc()?.doc.artboards[2].name, "U+1F58B");
        let unchanged = session.execute(cmd, &args)?;
        assert_eq!(unchanged["renamed"], json!([]));
        assert_eq!(unchanged["changed"], false);
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.artboards[0].name, "First");
        assert_eq!(session.doc()?.doc.artboards[1].name, "A");
        assert_eq!(session.doc()?.doc.artboards[2].name, "Third");
        let settings = json!({"family": "Assignment", "sequence": "ABC", "pairs": "AB -30"});
        session.execute("document.setFontSettings", &settings)?;
        let result = session.execute(cmd, &json!({"indices": [0], "characters": "D", "useArtboardNames": true}));
        assert!(result.is_err());
        assert_eq!(session.doc()?.doc.artboards[0].name, "First");
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "ABC");
        let result = session.execute(cmd, &json!({"indices": [2], "characters": "D", "useArtboardNames": true}))?;
        assert_eq!(result["renamed"], json!([0, 1, 2]));
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "");
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.artboards[2].name, "Third");
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "ABC");
        Ok(())
    }

    #[test]
    fn add_glyph_artboard_preserves_saved_sequence_mapping() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(275., 275.), None);
        session.execute("document.setFontSettings", &json!({"family": "Draft", "sequence": "β"})).unwrap();
        let add = json!({"character": "B"});
        let coverage = json!({"characters": "βB"});
        let before = session.execute("document.fontCoverage", &coverage).unwrap();
        let undo_steps = session.journal.len();

        let error = session.execute("document.addGlyphArtboard", &add).unwrap_err().to_string();
        assert!(error.contains("Rename each glyph artboard"), "{error}");
        assert_eq!(session.journal.len(), undo_steps);
        assert_eq!(session.execute("document.fontCoverage", &coverage).unwrap(), before);

        let by_name = json!({"family": "Draft", "sequence": ""});
        assert!(session.execute("document.setFontSettings", &by_name).is_err());
        session.execute("artboard.rename", &json!({"index": 0, "name": "U+03B2"})).unwrap();
        session.execute("document.setFontSettings", &by_name).unwrap();
        assert_eq!(session.execute("document.fontCoverage", &coverage).unwrap(), before);
        assert!(session.execute("document.addGlyphArtboard", &add).is_ok());
    }

    #[test]
    fn add_glyph_artboards_adds_every_missing_character_in_one_undo_step() {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute("document.addGlyphArtboards", &json!({"characters": "AB C\u{7}B "})).unwrap();
        assert_eq!(result, json!({"indices": [1, 2], "unsupported": [" ", "\u{7}"]}));
        let revision = session.doc().unwrap().revision;
        let boards = &session.doc().unwrap().doc.artboards;
        assert_eq!(boards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["A", "U+0042", "U+0043"]);
        for board in &boards[1..] {
            assert_eq!(board.rect.size(), boards[0].rect.size());
        }
        for (index, board) in boards.iter().enumerate() {
            assert!(boards[index + 1..].iter().all(|other| board.rect.intersect(other.rect).size().min_side() <= 0.));
        }
        assert_eq!(boards.iter().map(|board| board.id).collect::<BTreeSet<_>>().len(), 3);
        let coverage = session.execute("document.fontCoverage", &json!({"characters": "ABC"})).unwrap();
        assert_eq!(coverage["missing"], json!([]));

        let journaled = session.journal.len();
        let unchanged = session.execute("document.addGlyphArtboards", &json!({"characters": "CAB"})).unwrap();
        assert_eq!(unchanged["indices"], json!([]));
        assert_eq!(session.doc().unwrap().revision, revision);
        assert_eq!(session.journal.len(), journaled, "a call that adds nothing is not recorded");

        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn add_glyph_artboards_places_each_artboard_like_the_single_command() {
        // Each new artboard copies the first mapped character's artboard, which changes as earlier ones arrive.
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "Z".into();
        let blocker =
            Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(310., 0., 900., 500.)), vectorcraft_doc::Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, blocker).unwrap();
        let mut single = crate::Session::new();
        single.add_document(doc.clone(), None);
        for ch in ["D", "C", "B"] {
            single.execute("document.addGlyphArtboard", &json!({"character": ch})).unwrap();
        }
        let mut batch = crate::Session::new();
        batch.add_document(doc, None);
        batch.execute("document.addGlyphArtboards", &json!({"characters": "DCB"})).unwrap();
        let rects = |session: &crate::Session| session.doc().unwrap().doc.artboards.iter().map(|board| board.rect).collect::<Vec<_>>();
        assert_eq!(rects(&batch), rects(&single));
    }

    #[test]
    fn add_glyph_artboards_uses_named_and_saved_character_sets() {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "0".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute("document.addGlyphArtboards", &json!({"characterSet": "Digits"})).unwrap();
        assert_eq!(result["indices"].as_array().map(Vec::len), Some(9));
        let saved = json!({"family": "Draft", "characterSets": {"Punctuation": ".,;,"}});
        session.execute("document.setFontSettings", &saved).unwrap();
        let coverage = session.execute("document.fontCoverage", &json!({"characterSet": "Punctuation"})).unwrap();
        assert_eq!(coverage["missing"], json!([".", ",", ";"]));
        let result = session.execute("document.addGlyphArtboards", &json!({"characterSet": "Punctuation"})).unwrap();
        assert_eq!(result["indices"], json!([10, 11, 12]));
        let report = session.execute("document.fontCharacterSetCoverage", &json!({})).unwrap();
        let rows = report["sets"].as_array().unwrap();
        assert_eq!(rows.len(), CHARACTER_SETS.len() + 1);
        assert_eq!(rows[5], json!({"name": "Digits", "custom": false, "total": 10, "mapped": 10, "missing": 0}));
        // A document can have a saved set with the name of a built-in set, which its own set stands in front of.
        assert_eq!(rows.last(), Some(&json!({"name": "Punctuation", "custom": true, "total": 3, "mapped": 3, "missing": 0})));
        assert_eq!(rows[0], json!({"name": "Basic Latin", "custom": false, "total": 52, "mapped": 0, "missing": 52}));
        session.execute("document.setFontSettings", &json!({"family": "Draft"})).unwrap();
        let coverage = session.execute("document.fontCoverage", &json!({"characterSet": "Punctuation"})).unwrap();
        assert!(coverage["missing"].as_array().unwrap().contains(&json!("„")), "{coverage}");
    }

    #[test]
    fn built_in_character_sets_have_the_letters_and_signs_of_european_text() {
        for (name, characters) in [
            ("Latin Additions", "ŒœȘșȚțẞ"),
            ("Cyrillic Additions", "Ґґ"),
            ("Punctuation", ".,:;!?¡¿-–—…'\"‘’‚“”„‹›«»()[]&@"),
            ("Currency", "$¢£¥€₴₽₺₪₹"),
        ] {
            let set = builtin_character_set(name).unwrap_or_default();
            let missing: String = characters.chars().filter(|&ch| !set.contains(ch)).collect();
            assert_eq!(missing, "", "{name}");
        }
    }

    #[test]
    fn character_set_commands_reject_bad_parameters_without_changes() {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let undo_steps = session.journal.len();
        for (command, params, message) in [
            ("document.addGlyphArtboards", json!({"characterSet": "Klingon"}), "Unknown character set: Klingon"),
            ("document.addGlyphArtboards", json!({"characters": "B", "characterSet": "Digits"}), "not both"),
            ("document.addGlyphArtboards", json!({}), "Enter characters to check."),
            ("document.addGlyphArtboards", json!({"characters": 5}), "Enter characters to check."),
            ("document.addGlyphArtboards", json!({"characters": "B", "autoSpace": "yes"}), "Auto Space must be a boolean."),
            ("document.addGlyphArtboards", json!({"characters": "B", "extra": 1}), "unknown parameter `extra`"),
            ("document.fontCoverage", json!({"characterSet": 3}), "The character set must be a name."),
            ("document.fontCharacterSetCoverage", json!({"characters": "A"}), "unknown parameter `characters`"),
        ] {
            let error = session.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains(message), "{command} {params}: {error}");
        }
        let too_many: String = ('\u{4E00}'..).take(MAX_ADDED_GLYPH_ARTBOARDS + 1).collect();
        let error = session.execute("document.addGlyphArtboards", &json!({"characters": too_many})).unwrap_err().to_string();
        assert!(error.contains("at most 1,000"), "{error}");
        for sets in [
            json!({"Greek": "αβ"}),
            json!({" Mine": "αβ"}),
            json!({"": "αβ"}),
            json!({"Mine": ""}),
            json!({"Mine": "a b"}),
            json!({"Mine": "a\n"}),
            json!({"Mine": "a".repeat(4097)}),
            json!((0..=MAX_CUSTOM_CHARACTER_SETS).map(|n| (format!("Set {n}"), "a".to_owned())).collect::<BTreeMap<_, _>>()),
        ] {
            assert!(session.execute("document.setFontSettings", &json!({"family": "Draft", "characterSets": sets})).is_err(), "{sets}");
        }
        session.execute("document.setFontSettings", &json!({"family": "Draft", "sequence": "A"})).unwrap();
        let saved_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboards", &json!({"characters": "B"})).unwrap_err().to_string();
        assert!(error.contains("Rename each glyph artboard"), "{error}");
        assert_eq!(session.journal.len(), saved_steps);
        assert_eq!(saved_steps, undo_steps + 1);
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn built_in_character_sets_hold_only_letters_digits_or_signs() {
        for (name, _) in CHARACTER_SETS {
            let characters = builtin_character_set(name).unwrap();
            let signs = matches!(name, "Punctuation" | "Currency");
            assert!(characters.chars().all(|ch| !ch.is_whitespace() && ch.is_alphanumeric() != signs), "{name}");
            assert!(characters.chars().is_sorted_by(|a, b| a < b), "{name}");
        }
        assert_eq!(builtin_character_set("Greek").unwrap().chars().count(), 69);
        assert_eq!(builtin_character_set("Cyrillic").unwrap().chars().count(), 96);
        assert_eq!(builtin_character_set("Western European").unwrap().chars().count(), 62);
    }

    #[test]
    fn glyph_artboard_reports_invalid_source_dimensions() {
        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        // There is room under the source, but its width exceeds the artboard creation limit.
        let width = 3_999_900.;
        session.execute("artboard.setProps", &json!({"index": 0, "width": width})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
        let undo_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap_err().to_string();
        assert!(error.contains("width and height must be more than 0 and at most"), "{error}");
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
        assert_eq!(session.journal.len(), undo_steps);
    }

    #[test]
    fn font_advance_keeps_the_upper_limit_after_adding_a_glyph() -> Result<(), String> {
        let right = 100_000. - ARTBOARD_GAP;
        check_added_glyph_advance(1600.0499999999997, Rect::new(right - 100., 0., right, 100.), Point::new(100_000., 0.), 16_000)
    }

    #[test]
    fn font_advance_keeps_the_lower_limit_after_adding_a_glyph() -> Result<(), String> {
        let right = 131_072. - ARTBOARD_GAP;
        check_added_glyph_advance(0.05, Rect::new(right - 100., 0., right, 100.), Point::new(131_072., 0.), 1)
    }

    #[test]
    fn font_advance_keeps_the_lower_limit_in_a_neighbor_slot() -> Result<(), String> {
        check_added_glyph_advance(0.05, Rect::new(131_072., 0., MAX_COORD, 100.), Point::new(131_072., -100. - ARTBOARD_GAP), 1)
    }

    #[test]
    fn add_glyph_artboard_uses_nearby_space_on_an_infinite_canvas() {
        let mut doc = Document::new(100., 100.);
        doc.canvas = vectorcraft_doc::CanvasKind::Infinite;
        let source = Rect::new(8_000_000., 0., 8_000_100., 100.);
        doc.artboards[0].rect = source;
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.x0 > source.x1 && placed.x0 < source.x1 + source.width(), "{placed:?} is beside {source:?}");
        assert!(placed.y0 < source.y1 && placed.y1 > source.y0, "{placed:?} shares a row with {source:?}");
    }

    #[test]
    fn add_glyph_artboard_avoids_artwork_reaching_into_the_preferred_slot() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
        let artwork = Rect::new(preferred.x1 - 10., 20., preferred.x1 + 30., 80.);
        assert!(preferred.intersect(artwork).area() > 0.);
        assert!(!preferred.contains(artwork.center()));
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
    }

    #[test]
    fn add_glyph_artboard_avoids_a_shadow_on_a_group() {
        use std::sync::Arc;
        use vectorcraft_doc::Effect;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
        let geometry = Rect::new(preferred.x1 + 10., 20., preferred.x1 + 20., 80.);
        let shadow = geometry + craft_geom::Vec2::new(-30., 0.);
        assert!(preferred.intersect(geometry).area() <= 0.);
        assert!(preferred.intersect(shadow).area() > 0.);

        let path = Node::path(doc.alloc_id(), shapes::rectangle(geometry), Appearance::default_art());
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
        let mut appearance = Appearance::default();
        appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": -30, "y": 0, "blur": 0}), visible: true });
        group.appearance = appearance.into();
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.intersect(shadow).area() <= 0., "{placed:?} overlaps {shadow:?}");
    }

    fn check_added_glyph_advance(width: f64, reference_rect: Rect, copy_origin: Point, expected: u16) -> Result<(), String> {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(width, 100.);
        doc.artboards[0].name = "A".into();
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = reference_rect;
        doc.artboards.insert(0, reference);
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let mut settings = json!({"family": "Draft", "autoSpace": false});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).map_err(|e| e.to_string())?;
        let doc = &session.doc().map_err(|e| e.to_string())?.doc;
        assert_eq!(doc.artboards[2].rect.origin(), copy_origin);
        let centers = [doc.artboards[1].rect.center(), doc.artboards[2].rect.center()];

        settings["sample"] = json!("AB");
        let saved = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(saved["changed"], true);
        session
            .edit("Draw glyphs", |doc, _| {
                let layer = doc.layers[0].id;
                for Point { x, y } in centers {
                    // Assign by center so the outline can overhang a one-unit advance.
                    let shape = shapes::rectangle(Rect::new(x - 1., y - 30., x + 1., y + 30.));
                    let node = Node::path(doc.alloc_id(), shape, Appearance::default_art());
                    doc.insert(Some(layer), 0, node)?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let exported = session.execute("document.exportFont", &json!({"format": "ttf"})).map_err(|e| e.to_string())?;
        let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().ok_or("Missing font data")?).ok_or("Invalid font data")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        for ch in ['A', 'B'] {
            assert_eq!(face.glyph_index(ch).and_then(|id| face.glyph_hor_advance(id)), Some(expected), "{ch}");
        }
        Ok(())
    }

    #[test]
    fn font_advance_rejects_artboard_widths_beyond_the_limits() {
        for width in [1600.1, 1600.05, 0.049, 0.05_f64.next_down()] {
            let mut doc = Document::new(width, 100.);
            doc.artboards[0].name = "A".into();
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            let error = session.execute("document.setFontSettings", &json!({"family": "Draft", "autoSpace": false})).unwrap_err();
            assert!(error.to_string().contains("The glyph artboard has an invalid size.\nA"), "{error}");
        }
    }

    #[test]
    fn add_glyph_artboard_rejects_out_of_range_manual_advance() {
        let mut session = wide_glyph_with_saved_advance(false);
        let before = session.doc().unwrap().doc.artboards.clone();

        let error = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap_err();

        assert_eq!(
            error.to_string(),
            "invalid parameters for `document.addGlyphArtboard`: Resize the source glyph artboard or turn on Fit margins to visible outlines."
        );
        assert_eq!(session.doc().unwrap().doc.artboards, before);
    }

    #[test]
    fn add_glyph_artboard_accepts_out_of_range_advance_with_auto_space() {
        for (saved_auto_space, params) in [(false, json!({"character": "B", "autoSpace": true})), (true, json!({"character": "B"}))] {
            let mut session = wide_glyph_with_saved_advance(saved_auto_space);
            let result = session.execute("document.addGlyphArtboard", &params).unwrap();

            let boards = &session.doc().unwrap().doc.artboards;
            assert_eq!(boards.len(), 2);
            let added = &boards[result["index"].as_u64().unwrap() as usize];
            assert_eq!(added.rect.size(), boards[0].rect.size());
        }
    }

    #[test]
    fn add_glyph_artboard_rejects_non_boolean_auto_space() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(100., 100.), None);

        for auto_space in [json!("true"), Value::Null] {
            let error = session.execute("document.addGlyphArtboard", &json!({"character": "B", "autoSpace": auto_space})).unwrap_err();
            assert_eq!(error.to_string(), "invalid parameters for `document.addGlyphArtboard`: Auto Space must be a boolean.");
        }
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    fn wide_glyph_with_saved_advance(auto_space: bool) -> crate::Session {
        let mut doc = Document::new(1700., 100.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let settings = json!({
            "family": "Draft",
            "autoSpace": auto_space,
            "features": {"glyphMetrics": {"A": {"advance": 600, "leftBearing": 30}}}
        });
        session.execute("document.setFontSettings", &settings).unwrap();
        session
    }

    #[test]
    fn add_glyph_artboard_uses_open_space_through_the_registry() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        let source = doc.artboards[0].rect;
        let artwork = shapes::rectangle(Rect::new(source.x1 + ARTBOARD_GAP, 40., source.x1 + ARTBOARD_GAP + 80., 80.));
        let node = Node::path(doc.alloc_id(), artwork, Appearance::default_art());
        let center = node.geometric_bounds().unwrap().center();
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "β"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let index = result["index"].as_u64().unwrap() as usize;
        assert_eq!(glyph_artboards(doc, "").unwrap(), [('A', 0), ('β', index)]);
        assert_eq!(doc.artboards[index].rect.size(), source.size());
        assert!(!doc.artboards[index].rect.contains(center));
        for character in ["β", " ", "AB"] {
            assert!(session.execute("document.addGlyphArtboard", &json!({"character": character})).is_err());
        }
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 2);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn glyph_coverage_uses_character_mappings_and_preserves_missing_order() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "U+00C1".into();
        let mut board = doc.artboards[0].clone();
        board.name = "A".into();
        doc.artboards.push(board);
        let mapped = glyph_artboards(&doc, "")?;
        assert_eq!(mapped, vec![('A', 1), ('Á', 0)]);
        let coverage = glyph_coverage(&mapped, " AΩÁΩβ\u{2003}");
        assert_eq!(coverage.missing, vec!['Ω', 'β']);
        assert_eq!(coverage.unsupported, vec!['\u{2003}']);
        assert_eq!(group_kerning(&mapped, "AA -12", "AÁ", "Á", -22)?, "AA -12, AÁ -22, ÁÁ -22");
        assert!(group_kerning(&mapped, "", "AA", "Á", -22).is_err());
        assert!(group_kerning(&mapped, "", "A", "Z", -22).is_err());
        assert_eq!(glyph_artboards(&doc, "XY")?, vec![('X', 0), ('Y', 1)]);
        assert!(glyph_artboards(&doc, "XX").is_err());
        Ok(())
    }

    #[test]
    fn spacing_csv_export_uses_the_saved_sample_and_keeps_explicit_blank_samples() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 50., 280., 600.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof","sample":"A\r\nAA"})).map_err(|e| e.to_string())?;
        let mut export_csv = |sample: Option<&str>| -> Result<String, String> {
            let mut params = json!({"format":"csv"});
            if let Some(sample) = sample {
                params["sample"] = sample.into();
            }
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let csv = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing CSV data")?).ok_or("Invalid CSV data")?;
            String::from_utf8(csv).map_err(|e| e.to_string())
        };
        let saved = export_csv(None)?;
        assert_eq!(saved.lines().filter(|row| row.starts_with("2,A,")).count(), 2);
        assert_eq!(export_csv(Some(""))?.lines().count(), 1);
        assert_eq!(export_csv(Some(&"A".repeat(80)))?.lines().count(), 81);
        assert!(export_csv(Some(&"A".repeat(81))).is_err());
        assert!(export_csv(Some(&"A\n".repeat(20))).is_err());
        assert!(export_csv(Some("B")).is_err());
        Ok(())
    }

    #[test]
    fn coverage_and_group_kerning_queries_use_the_saved_mapping() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id = doc.next_artboard_id();
        board.name = "B".into();
        doc.artboards.push(board);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof","sequence":"XY","pairs":"XY -20"})).map_err(|e| e.to_string())?;
        let revision = session.active().ok_or("Missing document")?.revision;
        let result = session.execute("document.fontCoverage", &json!({"characters":"YA"})).map_err(|e| e.to_string())?;
        assert_eq!(result["glyphs"][1], json!({"character":"Y","index":1}));
        assert_eq!(result["missing"], json!(["A"]));
        let result = session.execute("document.groupKerning", &json!({"left":"Y","right":"X","adjustment":-10})).map_err(|e| e.to_string())?;
        assert_eq!(result["pairs"], "XY -20, YX -10");
        let params = json!({"left":"B","right":"A","adjustment":-10,"sequence":"","pairs":""});
        let result = session.execute("document.groupKerning", &params).map_err(|e| e.to_string())?;
        assert_eq!(result["pairs"], "BA -10");
        assert!(session.execute("document.fontCoverage", &json!({"characters":"A","sequence":false})).is_err());
        assert!(session.execute("document.groupKerning", &json!({"left":"Y","right":"X","adjustment":-32769})).is_err());
        assert_eq!(session.active().ok_or("Missing document")?.revision, revision);
        Ok(())
    }

    #[test]
    fn group_kerning_preserves_the_pair_list_when_the_adjustments_match() -> Result<(), String> {
        let mapped: Vec<_> = ('A'..='B').enumerate().map(|(index, ch)| (ch, index)).collect();
        let input = "BA -20, AA -10";
        assert_eq!(group_kerning(&mapped, input, "B", "A", -20)?, input);
        assert_eq!(group_kerning(&mapped, input, "B", "A", -19)?, "AA -10, BA -19");
        assert!(group_kerning(&mapped, "BA -20, BA -10", "B", "A", -19).is_err());
        assert!(group_kerning(&mapped, "BC -20", "B", "A", -19).is_err());
        assert!(group_kerning(&mapped, input, "", "A", -19).is_err());
        Ok(())
    }

    use craft_geom::{Point, Rect, Shape, shapes};
    use vectorcraft_doc::{Appearance, Node};
    #[test]
    fn sample_ignores_unused_advances_and_invisible_gradients() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.;
        }
        let invisible = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.);
        for (i, art) in [Appearance::default_art(), invisible].into_iter().enumerate() {
            let x = 20. + i as f64 * 300.;
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 100., x + 150., 500.)), art);
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut b = doc.artboards[0].clone();
        b.id += 1;
        b.name = "B".into();
        b.rect = Rect::new(650., 0., 20650., 1000.);
        doc.artboards.push(b);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for fit in [false, true] {
            let params = json!({"sample":"AA","autoSpace":fit,"gap":50});
            let result = session.execute("document.suggestKerning", &params).map_err(|e| e.to_string())?;
            assert_eq!(result["pairs"], if fit { "AA -50" } else { "AA -400" });
        }
        Ok(())
    }

    #[test]
    fn fitted_width_can_replace_an_oversized_advance() -> Result<(), String> {
        let mut doc = Document::new(1000., 50.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(900., 5., 920., 40.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut params = json!({"family":"Proof", "format":"ttf"});
        assert!(session.execute("document.exportFont", &params).is_err());
        params["autoSpace"] = json!(true);
        session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn draft_settings_accept_an_open_path() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut path = BezPath::new();
        path.move_to((10., 10.));
        path.line_to((240., 60.));
        path.line_to((150., 420.));
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let settings = json!({"family":"Draft"});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        let before = session.journal.len();
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], false);
        assert_eq!(session.journal.len(), before);
        assert!(session.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        Ok(())
    }

    fn ligature_caret_draft() -> crate::Session {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "ﬁ".into();
        for (offset, name) in [(1, "f"), (2, "i")] {
            let mut board = doc.artboards[0].clone();
            board.id += offset;
            board.name = name.into();
            let x = f64::from(offset) * 650.;
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session
    }

    #[test]
    fn draft_ligature_caret_bounds_are_checked_for_fixed_width_settings() -> Result<(), String> {
        let mut session = ligature_caret_draft();
        let mut settings = json!({"family":"Draft","autoSpace":false,"features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=600"}});
        let error = session.execute("document.setFontSettings", &settings).err().ok_or("A caret at the fixed advance was accepted")?.to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");

        settings["autoSpace"] = json!(true);
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], true);
        Ok(())
    }

    #[test]
    fn assignment_checks_carets_against_fixed_advances_before_saving_fixed_spacing() -> crate::Result<()> {
        let mut session = ligature_caret_draft();
        session.edit("Add spare artboard", |doc, _| {
            let mut spare = doc.artboards[0].clone();
            spare.id = 4;
            spare.name = "Spare".into();
            spare.rect = Rect::new(1950., 0., 2550., 1000.);
            doc.artboards.push(spare);
            Ok(())
        })?;
        let settings = json!({"family":"Draft","autoSpace":true,"features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=600"}});
        session.execute("document.setFontSettings", &settings)?;
        let command = "document.assignFontGlyphs";
        let error = session.execute(command, &json!({"indices": [3], "characters": "B", "autoSpace": false})).unwrap_err().to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[3].name, "Spare");
        assert_eq!(session.execute(command, &json!({"indices": [3], "characters": "B", "autoSpace": true}))?["changed"], true);
        Ok(())
    }

    #[test]
    fn assignment_caret_check_keeps_width_checks_on_changed_glyphs() -> crate::Result<()> {
        let mut session = ligature_caret_draft();
        session.edit("Add spare artboard", |doc, _| {
            let mut spare = doc.artboards[0].clone();
            spare.id = 4;
            spare.name = "Spare".into();
            spare.rect = Rect::new(1950., 0., 2550., 1000.);
            doc.artboards.push(spare);
            Ok(())
        })?;
        session.execute("document.setFontSettings", &json!({"family":"Draft","features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=300"}}))?;
        session.edit("Widen unrelated glyph artboard", |doc, _| {
            doc.artboards[1].rect.x1 = doc.artboards[1].rect.x0 + 20_000.;
            Ok(())
        })?;
        // The unchanged f artboard is out of range; only the renamed artboard's advance is checked.
        let result = session.execute("document.assignFontGlyphs", &json!({"indices": [3], "characters": "B"}))?;
        assert_eq!(result["renamed"], json!([3]));
        Ok(())
    }

    #[test]
    fn auto_spaced_draft_rejects_carets_at_the_advance_limit() -> Result<(), String> {
        let mut session = ligature_caret_draft();
        let mut settings = json!({"family":"Draft","autoSpace":true,"features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=16000"}});
        let error = session.execute("document.setFontSettings", &settings).err().ok_or("A caret at the auto-spacing limit was accepted")?.to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");

        settings["features"]["ligatureCarets"] = json!("ﬁ=15999");
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], true);
        Ok(())
    }

    #[test]
    fn auto_spaced_draft_checks_carets_against_custom_advances() -> Result<(), String> {
        let mut session = ligature_caret_draft();
        let features = json!({"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=150","glyphMetrics":{"ﬁ":{"advance":100,"leftBearing":0}}});
        let mut settings = json!({"family":"Draft","autoSpace":true,"features":features});
        let error = session.execute("document.setFontSettings", &settings).err().ok_or("A caret past a custom advance was accepted")?.to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");

        settings["features"]["ligatureCarets"] = json!("ﬁ=99");
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], true);
        Ok(())
    }

    #[test]
    fn unchanged_settings_recheck_the_current_character_map() {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let settings = json!({"family":"Proof","features":{"alternates":"A=B"}});
        doc.unknown.insert(KEY.into(), settings.clone());
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let before = session.journal.len();
        assert!(session.execute("document.setFontSettings", &settings).is_err());
        assert_eq!(session.journal.len(), before);
    }

    #[test]
    fn weight_drafts_and_composed_proofs() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        for i in 1..4 {
            let mut b = doc.artboards[0].clone();
            b.id += i;
            let x = f64::from(i) * 650.;
            b.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(b);
        }
        let mut draft = crate::Session::new();
        draft.add_document(doc.clone(), None);
        let settings = json!({"family":"Draft","sequence":"ABCD","features":{"weightMasters":"A=B"}});
        draft.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert!(draft.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        for i in 0..4 {
            let x = i as f64 * 650.;
            let path = shapes::rectangle(Rect::new(x + 20., 100., x + 100. + 80. * i as f64, 600.));
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut request = json!({"format":"png","family":"Demo","sequence":"e\u{301}éZ","features":{"ligatures":"ee=Z"}});
        request["sample"] = json!("e\u{301}");
        let composed = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
        request["sample"] = json!("é");
        let expected = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
        assert!(composed["dataBase64"] == expected["dataBase64"]);
        Ok(())
    }

    #[test]
    fn draft_spacing_does_not_require_finished_glyphs() -> Result<(), String> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(300., 500.), None);
        let draft = json!({"family":"Proof", "sequence":"A", "autoSpace":true});
        session.execute("document.setFontSettings", &draft).map_err(|e| e.to_string())?;
        assert!(session.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        Ok(())
    }
    #[test]
    fn suggestions_report_missing_artwork() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(300., 500.), None);
        assert!(session.execute("document.suggestKerning", &json!({"sequence":"A","sample":"AA"})).is_err());
    }
    #[test]
    fn font_command_unites_opposite_windings_and_rejects_clips() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        for (i, x) in [20., 120.].into_iter().enumerate() {
            let mut path = shapes::rectangle(Rect::new(x, 100., x + 200., 400.));
            if i == 1 {
                path = PathData::from_bezpath(&path.to_bezpath().reverse_subpaths());
            }
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc.clone(), None);
        let settings = json!({"family":"Example"});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        let steps = session.journal.len();
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(session.journal.len(), steps);
        assert!(session.execute("document.setFontSettings", &json!({"family":"Example","features":[]})).is_err());
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","features":[]})).is_err());
        let color = json!({"family":"Example","features":{"layers":"A=A#ff0000"}});
        session.execute("document.setFontSettings", &color).map_err(|e| e.to_string())?;
        session.execute("document.setFontSettings", &color).map_err(|e| e.to_string())?;
        assert_eq!(session.journal.len(), steps + 1);
        for (extra, red) in [(json!({}), true), (json!({"features":{}}), false)] {
            let mut request = extra;
            request["format"] = json!("png");
            request["sample"] = json!("A");
            let data = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing proof")?).ok_or("Invalid proof data")?;
            let proof = tiny_skia::Pixmap::decode_png(&bytes).map_err(|e| e.to_string())?;
            assert_eq!(proof.data().as_chunks::<4>().0.contains(&[255, 0, 0, 255]), red);
        }
        let result = session.execute("document.exportFont", &json!({"format":"otf","family":"Example"})).map_err(|e| e.to_string())?;
        assert!(result["dataBase64"].as_str().is_some_and(|s| s.starts_with("T1RU")));
        let opts = json!({"family":"Example","autoSpace":true,"margin":45});
        session.execute("document.setFontSettings", &opts).map_err(|e| e.to_string())?;
        let before = session.journal.len();
        let suggested = session.execute("document.suggestKerning", &json!({"sample":"AA","gap":60})).map_err(|e| e.to_string())?;
        assert_eq!(suggested["pairs"], "AA -30");
        assert_eq!(session.journal.len(), before);
        for invalid in [json!({"gap":501}), json!({"gap":null}), json!({"gap":-1}), json!({"path":"file.ttf"})] {
            assert!(session.execute("document.suggestKerning", &invalid).is_err());
        }
        for invalid in [json!({"margin":501}), json!({"margin":-1}), json!({"autoSpace":null}), json!({"autoSpace":"true"})] {
            let mut params = invalid;
            params["format"] = json!("otf");
            assert!(session.execute("document.exportFont", &params).is_err());
        }
        for (params, expected) in [(json!({"format":"otf"}), 390), (json!({"format":"ttf","autoSpace":false}), 600)] {
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing bytes")?).ok_or("Invalid font data")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            assert_eq!(face.glyph_index('A').and_then(|id| face.glyph_hor_advance(id)), Some(expected));
        }
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","family":"Example","baseline":1001})).is_err());
        let letters = collect(&doc, "", 800)?;
        assert!(letters[&'A'].0.contains(craft_geom::Point::new(150., 550.)));
        let mut overlap = doc.clone();
        let mut reference = overlap.artboards[0].clone();
        reference.name = "Reference artwork".into();
        overlap.artboards.push(reference);
        assert!(collect(&overlap, "", 800).is_err());
        let mut painted = doc.clone();
        std::sync::Arc::make_mut(&mut painted.layers[0]).appearance = Appearance::default_art().into();
        assert!(collect(&painted, "", 800).is_err());
        std::sync::Arc::make_mut(&mut doc.layers[0]).set_clips(true);
        assert!(collect(&doc, "", 800).is_err());
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn font_export_preserves_the_open_drawing() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 20., 100., 200.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let path = std::env::temp_dir().join(format!("vc-font-source-{}.vectorcraft", std::process::id()));
        std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, Some(path.to_string_lossy().into_owned()));
        let result = session.execute("document.exportFont", &json!({"format":"otf","family":"Example","path":path,"acknowledgeLoss":true}));
        let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        assert!(result.is_err());
        assert_eq!(size, 0);
        Ok(())
    }
}
