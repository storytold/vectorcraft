/// Three pages of widths 100, 200 and 300 pt, the second with every box set.
fn three_pages() -> Vec<u8> {
    let mut second = PdfPage::new(200.0, 400.0, "0 0 1 rg 20 30 40 50 re f");
    second.crop = Some([10.0, 10.0, 190.0, 390.0]);
    second.bleed = Some([5.0, 5.0, 195.0, 395.0]);
    second.trim = Some([15.0, 15.0, 185.0, 385.0]);
    second.art = Some([20.0, 20.0, 120.0, 220.0]);
    pdf(&[PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), second, PdfPage::new(300.0, 100.0, "")], None)
}
