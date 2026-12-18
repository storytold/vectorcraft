//! AcroForm fields and their widgets after editing page artwork (ISO 32000-1 §§12.5, 12.7).

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Dict, Name, ObjectIdentifier, Stream, String as PdfString};
use craft_geom::Rect;
use vectorcraft_color::Color;
use vectorcraft_testkit::pdf::{PdfPage, pdf, pdf_with_catalog};

use super::{add, close, leaves, rect_node};
use crate::{PdfOptions, export, import};

const ORCHID: &str = "BT /Helv 12 Tf 2 5 Td (Orchid) Tj ET";
const POPPY: &str = "BT /Helv 12 Tf 2 5 Td (Poppy) Tj ET";
const CHECKED: &str = "2 w 3 10 m 8 4 l 17 17 l S";

fn appearance(width: u32, operators: &str) -> String {
    format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 {width} 20] /Resources << /Font << /Helv 12 0 R >> >> /Length {} >>\nstream\n{operators}\nendstream",
        operators.len()
    )
}

/// The first text field has a separate widget. The other fields are their own widgets.
fn filled_form() -> Vec<u8> {
    let mut pages = [PdfPage::new(160.0, 120.0, "5 5 15 15 re f"), PdfPage::new(160.0, 120.0, "5 5 30 30 re f")];
    pages[0].entries = "/Annots [9 0 R 10 0 R]".into();
    pages[1].entries = "/Annots [11 0 R]".into();
    let objects = [
        "<< /Fields [8 0 R 10 0 R 11 0 R] /DR << /Font << /Helv 12 0 R >> >> /DA (/Helv 12 Tf 0 g) >>",
        "<< /FT /Tx /T (Sample) /V (Orchid) /Ff 2 /Kids [9 0 R] >>",
        "<< /Subtype /Widget /Parent 8 0 R /P 3 0 R /Rect [10 80 90 100] /AP << /N 13 0 R >> >>",
        "<< /Subtype /Widget /FT /Btn /T (Marked) /V /Yes /AS /Yes /P 3 0 R /Rect [110 80 130 100] /AP << /N << /Yes 15 0 R /Off 16 0 R >> >> >>",
        "<< /Subtype /Widget /FT /Tx /T (Reserve) /V (Poppy) /P 5 0 R /Rect [10 80 90 100] /AP << /N 14 0 R >> >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &appearance(80, ORCHID),
        &appearance(80, POPPY),
        &appearance(20, CHECKED),
        &appearance(20, "q Q"),
    ];
    pdf_with_catalog(&pages, &objects, "/AcroForm 7 0 R", None)
}

fn check_text(field: &Dict<'_>, widget: &Dict<'_>, name: &str, value: &str, appearance: &str, font: &Dict<'_>) {
    assert_eq!(widget.get::<[f32; 4]>(b"Rect"), Some([10.0, 80.0, 90.0, 100.0]));
    assert_eq!(field.get::<Name<'_>>(b"FT").unwrap().as_ref(), b"Tx");
    assert_eq!(field.get::<PdfString<'_>>(b"T").unwrap().as_bytes(), name.as_bytes());
    assert_eq!(field.get::<PdfString<'_>>(b"V").unwrap().as_bytes(), value.as_bytes());
    let normal = widget.get::<Dict<'_>>(b"AP").unwrap().get::<Stream<'_>>(b"N").unwrap();
    assert_eq!(normal.decoded().unwrap().as_ref(), appearance.as_bytes());
    let resources = normal.dict().get::<Dict<'_>>(b"Resources").unwrap();
    assert_eq!(resources.get::<Dict<'_>>(b"Font").unwrap().get::<Dict<'_>>(b"Helv").unwrap().obj_id(), font.obj_id());
}

fn check_form(file: &Pdf) {
    let root = file.xref().get::<Dict<'_>>(file.xref().root_id()).unwrap();
    let form = root.get::<Dict<'_>>(b"AcroForm").expect("catalog form");
    let fonts = form.get::<Dict<'_>>(b"DR").unwrap().get::<Dict<'_>>(b"Font").unwrap();
    let font = fonts.get::<Dict<'_>>(b"Helv").unwrap();
    assert_eq!(font.get::<Name<'_>>(b"BaseFont").unwrap().as_ref(), b"Helvetica");
    assert_eq!(form.get::<PdfString<'_>>(b"DA").unwrap().as_bytes(), b"/Helv 12 Tf 0 g");
    let fields: Vec<_> = form.get::<Array<'_>>(b"Fields").unwrap().iter::<Dict<'_>>().collect();
    let [sample, marked, reserve] = fields.as_slice() else { panic!("expected three fields") };
    let child = sample.get::<Array<'_>>(b"Kids").unwrap().iter::<Dict<'_>>().next().unwrap();
    assert_eq!(ObjectIdentifier::from(child.get_ref(b"Parent").unwrap()), sample.obj_id().unwrap());
    assert_eq!(sample.get::<u32>(b"Ff"), Some(2));
    check_text(sample, &child, "Sample", "Orchid", ORCHID, &font);
    check_text(reserve, reserve, "Reserve", "Poppy", POPPY, &font);
    assert_eq!(marked.get::<Name<'_>>(b"FT").unwrap().as_ref(), b"Btn");
    assert_eq!(marked.get::<PdfString<'_>>(b"T").unwrap().as_bytes(), b"Marked");
    assert_eq!(marked.get::<Name<'_>>(b"V").unwrap().as_ref(), b"Yes");
    assert_eq!(marked.get::<Name<'_>>(b"AS").unwrap().as_ref(), b"Yes");
    let states = marked.get::<Dict<'_>>(b"AP").unwrap().get::<Dict<'_>>(b"N").unwrap();
    assert_eq!(states.get::<Stream<'_>>(b"Yes").unwrap().decoded().unwrap().as_ref(), CHECKED.as_bytes());
    assert_eq!(states.get::<Stream<'_>>(b"Off").unwrap().decoded().unwrap().as_ref(), b"q Q");

    assert_eq!(file.pages().len(), 2);
    for (page, expected) in file.pages().iter().zip([vec![child.obj_id().unwrap(), marked.obj_id().unwrap()], vec![reserve.obj_id().unwrap()]]) {
        let annots = page.raw().get::<Array<'_>>(b"Annots").unwrap();
        let widgets = annots.iter::<Dict<'_>>().filter(|d| d.get::<Name<'_>>(b"Subtype").unwrap().as_ref() == b"Widget");
        let ids: Vec<_> = widgets
            .map(|w| {
                assert_eq!(ObjectIdentifier::from(w.get_ref(b"P").unwrap()), page.raw().obj_id().unwrap());
                w.obj_id().unwrap()
            })
            .collect();
        assert_eq!(ids, expected);
    }
}

/// The new artwork and the link it generates should both survive alongside any form.
fn edit_art(bytes: &[u8]) -> Pdf {
    let mut doc = import(bytes).unwrap();
    let bounds = Rect::new(50.0, 60.0, 90.0, 85.0);
    let mut art = rect_node(bounds, Color::rgb(1.0, 0.0, 0.0));
    art.edit_attrs(|a| a.url = "https://example.org/".into());
    add(&mut doc, art);
    let bytes = export(&doc, &PdfOptions::default()).unwrap();
    let reopened = import(&bytes).unwrap();
    assert!(leaves(&reopened).iter().filter_map(|n| n.geometric_bounds()).any(|b| close(b, bounds, 0.01)));
    let file = Pdf::new(bytes).unwrap();
    let annots = file.pages()[0].raw().get::<Array<'_>>(b"Annots").unwrap();
    assert!(annots.iter::<Dict<'_>>().any(|d| d.get::<Name<'_>>(b"Subtype").unwrap().as_ref() == b"Link"));
    file
}

#[test]
fn editing_art_preserves_fields_widgets_and_appearances() {
    let bytes = filled_form();
    check_form(&Pdf::new(bytes.clone()).unwrap());
    check_form(&edit_art(&bytes));
}

#[test]
fn editing_a_plain_pdf_adds_no_form() {
    let file = edit_art(&pdf(&[PdfPage::new(160.0, 120.0, "5 5 15 15 re f")], None));
    let root = file.xref().get::<Dict<'_>>(file.xref().root_id()).unwrap();
    assert!(!root.contains_key(b"AcroForm"));
    assert_eq!(file.pages()[0].raw().get::<Array<'_>>(b"Annots").unwrap().raw_iter().count(), 1);
}

/// A single merged field and widget in a direct form dictionary.
fn small_form(entries: &str, field: &str) -> Vec<u8> {
    let mut page = PdfPage::new(120.0, 80.0, "1 1 5 5 re f");
    page.entries = "/Annots [5 0 R]".into();
    let widget = format!("<< /Subtype /Widget /Rect [2 6 90 26] /T (Note) /FT /Tx {field} >>");
    pdf_with_catalog(&[page], &[&widget], &format!("/AcroForm << /Fields [5 0 R] {entries} >>"), None)
}

#[test]
fn unsupported_forms_report_loss_without_copying_actions_or_signatures() {
    use crate::{ImportOptions, import_with_report};
    let nested = format!("/Opt {}(choice){}", "[".repeat(34), "]".repeat(34));
    for (form, field, warning) in [
        ("", &*nested, "form fields"),
        ("", "/A << /S /Named /N /NextPage >>", "form fields"),
        ("/XFA []", "", "XFA"),
        ("/SigFlags 1", "", "signatures"),
        ("", "/AA << /E << /S /Named /N /NextPage >> >>", "form fields"),
        ("", "/Foo << /Type /Page >>", "form fields"),
    ] {
        let bytes = small_form(form, field);
        let read = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert!(read.warnings.iter().any(|s| s.contains(warning)), "{:?}", read.warnings);
        let output = export(&read.document, &PdfOptions::default()).unwrap();
        assert!(!crate::open_pdf(&output, None).unwrap().has_form());
    }
}

#[test]
fn exporting_only_some_pages_must_not_leak_the_other_pages_fields() {
    let doc = import(&filled_form()).unwrap();
    for pages in [vec![0], vec![1, 0], vec![1, 1]] {
        let opts = PdfOptions { artboards: Some(pages), ..Default::default() };
        assert!(matches!(export(&doc, &opts), Err(crate::PdfError::BadSetting(reason)) if reason.contains("all pages")));
    }
}

#[test]
fn form_values_come_from_the_pdf_even_when_its_artwork_is_restored() {
    let mut doc = import(&small_form("/NeedAppearances true", "/V (Blue) /TU null")).unwrap();
    let art = crate::without_form(&doc);
    let plain = export(&art, &PdfOptions::default()).unwrap();
    assert!(!crate::open_pdf(&plain, None).unwrap().has_form());
    let bytes = small_form("/NeedAppearances true", "/V (Green) /TU null");
    let file = crate::open_pdf(&bytes, None).unwrap();
    let mut notes = vec![];
    file.restore_form(&mut doc, crate::CropTo::Crop, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    let mut opts = PdfOptions::default();
    opts.settings.fast_web_view = true;
    let reread = Pdf::new(export(&doc, &opts).unwrap()).unwrap();
    let form = reread.xref().get::<Dict<'_>>(reread.xref().root_id()).unwrap().get::<Dict<'_>>(b"AcroForm").unwrap();
    assert_eq!(form.get::<bool>(b"NeedAppearances"), Some(true));
    let field = form.get::<Array<'_>>(b"Fields").unwrap().iter::<Dict<'_>>().next().unwrap();
    assert_eq!(field.get::<PdfString<'_>>(b"V").unwrap().as_bytes(), b"Green");
}

#[test]
fn standards_that_restrict_annotations_do_not_receive_unchecked_forms() {
    let doc = import(&filled_form()).unwrap();
    let mut opts = PdfOptions::default();
    opts.settings.standard = crate::Standard::PdfA2b;
    assert!(matches!(export(&doc, &opts), Err(crate::PdfError::BadSetting(reason)) if reason.contains("form fields")));
}

#[test]
fn damaged_native_form_data_cannot_escape_its_own_objects() {
    use serde_json::json;
    let source = import(&small_form("", "/V (Blue)")).unwrap();
    for (path, replacement) in [
        ("/objects/0", json!({"Dict": {}})),
        ("/objects/0/Dict/Fields", json!({"Array": [{"Ref": 999}]})),
        ("/objects/1/Dict/V", json!({"Bytes": "@"})),
        ("/objects/1/Dict/V", json!({"Dict": {"AA": "Null"}})),
        ("/objects/1", json!({"Corrupt": 42})),
        ("/objects/1", json!("Null")),
        ("/objects/1/Dict/Subtype", json!({"Name": "Link"})),
        ("/objects/1/Dict/V", json!({"Stream": [{}, ""]})),
        ("/objects/1/Dict/V", json!({"Ref": 999})),
        ("/pages/0/widgets", json!([1, 1])),
    ] {
        let mut doc = source.clone();
        let form = doc.unknown.get_mut("pdfAcroForm").unwrap();
        *form.pointer_mut(path).unwrap() = replacement;
        assert!(matches!(export(&doc, &PdfOptions::default()), Err(crate::PdfError::Write(_))), "{path}");
    }
}

#[test]
fn import_warns_before_leaving_out_fields_on_a_partial_or_rotated_document() {
    use crate::{ImportOptions, import_with_report, is_form_loss};
    let options = ImportOptions { pages: Some(vec![0]), ..Default::default() };
    let read = import_with_report(&filled_form(), &options).unwrap();
    assert!(read.warnings.iter().any(|note| is_form_loss(note)));
    assert!(!crate::has_form(&read.document));

    let mut page = PdfPage::new(100.0, 100.0, "1 2 3 4 re f");
    page.rotate = 90;
    let source = pdf_with_catalog(&[page], &["<< /FT /Tx /T (Name) /V (Blue) >>"], "/AcroForm << /Fields [5 0 R] >>", None);
    let read = import_with_report(&source, &Default::default()).unwrap();
    assert!(read.warnings.iter().any(|note| is_form_loss(note)));
    assert!(!crate::has_form(&read.document));
}

#[test]
fn only_a_malformed_form_needs_a_warning_when_there_are_no_fields() {
    use crate::{ImportOptions, import_with_report, is_form_loss};
    for (entries, malformed) in [("/Fields []", false), ("/NeedAppearances true", true)] {
        let catalog = format!("/AcroForm << {entries} >>");
        let bytes = pdf_with_catalog(&[PdfPage::new(120.0, 80.0, "")], &[], &catalog, None);
        let read = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let mut doc = read.document;
        let mut notes = read.warnings;
        crate::open_pdf(&bytes, None).unwrap().restore_form(&mut doc, crate::CropTo::Crop, &mut notes);
        assert_eq!(notes.iter().filter(|n| is_form_loss(n)).count(), usize::from(malformed));
        assert!(!crate::has_form(&crate::without_form(&doc)));
    }
}

#[test]
fn a_page_without_widgets_stays_plain_and_cannot_change_the_forms_scale() {
    let field = "<< /Subtype /Widget /Rect [2 6 90 26] /T (Note) /FT /Tx /V (Blue) >>";
    for width in [595.2756, 15_000.0] {
        let mut pages = vec![PdfPage::new(width, 841.8898, ""); 3];
        pages[2].entries = "/Annots [9 0 R]".into();
        let bytes = pdf_with_catalog(&pages, &[field], "/AcroForm << /Fields [9 0 R] >>", None);
        let mut doc = import(&bytes).unwrap();
        let mut opts = PdfOptions::default();
        opts.settings.compatibility = crate::Compatibility::Pdf17;
        opts.settings.long_pages_in_points = false;
        let output = export(&doc, &opts);
        assert_eq!(crate::check_form_layout(&doc, &opts).is_ok(), output.is_ok(), "batch preflight must agree with the writer");
        if width > 14_400.0 {
            assert!(matches!(output, Err(crate::PdfError::BadSetting(reason)) if reason.contains("all pages")));
        } else {
            let saved = output.unwrap();
            let file = Pdf::new(saved.clone()).unwrap();
            assert!(!file.pages()[0].raw().contains_key(b"Annots"));
            assert_eq!(file.pages()[2].raw().get::<Array<'_>>(b"Annots").unwrap().raw_iter().count(), 1);
            let mut notes = vec![];
            crate::open_pdf(&saved, None).unwrap().restore_form(&mut doc, crate::CropTo::Crop, &mut notes);
            assert!(crate::has_form(&doc), "{notes:?}");
            doc.artboards[2].rect.x1 += 1.0;
            assert!(matches!(export(&doc, &opts), Err(crate::PdfError::BadSetting(_))));
        }
    }
}

#[test]
fn an_incomplete_pdf_cannot_silently_skip_the_form() {
    use serde::Deserialize;

    let doc = import(&filled_form()).unwrap();
    let form = crate::acroform::Form::deserialize(&doc.unknown["pdfAcroForm"]).unwrap();
    let mut output = export(&crate::without_form(&doc), &PdfOptions::default()).unwrap();
    output.truncate(output.windows(5).position(|s| s == b"xref\n").unwrap());
    assert!(matches!(form.write(output), Err(crate::PdfError::Write(_))));
}
