//! Spot inks whose names are longer than a PostScript name can be (127 bytes).

use super::*;

/// The warnings of `out` for shortened ink names.
fn shortened(out: &EpsOutput) -> Vec<&String> {
    out.warnings.iter().filter(|w| w.contains("127 bytes")).collect()
}

#[test]
fn long_ink_names_are_shortened_alike_in_every_color_space_and_the_header() {
    let stem = "v".repeat(127);
    let long = [format!("{stem}A"), format!("{stem}B")];
    let mut d = spot_gradient_doc(vec![spot_stop(0.0, &long[0], GOLD, 1.0), spot_stop(1.0, &long[1], LEAF, 1.0)]);
    d.swatches.extend([spot_swatch(&long[0], GOLD), spot_swatch(&long[1], LEAF)]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    let numbered = format!("{} 2", "v".repeat(115));
    assert!(ps.contains(&format!("/VCsp0 [/Separation ({stem}) cvn /DeviceCMYK {{")), "{ps}");
    assert!(ps.contains(&format!("/VCsp1 [/Separation ({numbered}) cvn /DeviceCMYK {{")), "{ps}");
    assert!(ps.contains(&format!("/VCdn0 [/DeviceN [({stem}) cvn ({numbered}) cvn ] /DeviceCMYK")), "{ps}");
    assert!(ps.contains(&format!("%%DocumentCustomColors: ({stem})\n%%+ ({numbered})\n%%CMYKCustomColor: 0 0.2 0.8 0.1 ({stem})\n")), "{ps}");
    checked_page(&ps);
    let warnings = shortened(&out);
    assert_eq!(warnings.len(), 2, "one warning an ink: {warnings:?}");
    assert!(warnings[0].contains(&format!("`{stem}`")) && warnings[1].contains(&format!("`{numbered}`")), "{warnings:?}");
}

/// The 127th byte of the name is inside a character, which is left out whole.
#[test]
fn a_long_ink_name_is_cut_between_two_characters() {
    let d = spot_and_plain_doc(&"é".repeat(70), GOLD, 1.0);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains(&format!("[/Separation ({}) cvn ", r"\303\251".repeat(63))), "{ps}");
}

#[test]
fn an_ink_name_of_127_bytes_is_written_whole() {
    let name = "v".repeat(127);
    let d = spot_and_plain_doc(&name, GOLD, 1.0);
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(text(&out).contains(&format!("[/Separation ({name}) cvn ")), "{}", text(&out));
    assert!(shortened(&out).is_empty(), "{:?}", out.warnings);
}

#[test]
fn editable_eps_keeps_the_full_ink_name_and_any_other_program_ink() {
    let name = "v".repeat(128);
    let other = "w".repeat(127);
    let d = spot_and_plain_doc(&name, GOLD, 1.0);
    let options = opts(&d);
    let (editing, _) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&d, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    assert!(native(&out.bytes).is_none());

    let with_other = text(&out).replacen("%%EndComments\n", &format!("%%CMYKCustomColor: 1 0 1 0 ({other})\n%%EndComments\n"), 1);
    for (bytes, expected) in [(out.bytes.as_slice(), vec![name.as_str()]), (with_other.as_bytes(), vec![name.as_str(), other.as_str()])] {
        let read = import_trusting(bytes, true, true).unwrap();
        let mut inks: Vec<_> = read.document.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
        inks.sort_unstable();
        assert_eq!(inks, expected, "{:?}", read.warnings);
    }
}
