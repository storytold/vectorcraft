//! Builders of the Word 97-2003 documents (`.doc`) that `cases.rs` lists, each given the number of
//! parts it repeats. The structures are those of [MS-DOC]
//! (<https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/262caa01-60a5-479e-b710-1e966936a524>),
//! whose section numbers the comments give.

use std::io::Write as _;

/// The letters of a part, before the character that ends it.
const WORD: &[u8] = b"words";
/// The bytes and the characters of a part: 8-bit text.
const PART: usize = WORD.len() + 1;
/// Where the text starts in the `WordDocument` stream.
const TEXT_AT: usize = 1024;
/// The bytes of a page of properties.
const PAGE: usize = 512;

/// The size of part `i`'s type in points.
pub fn size(i: usize) -> usize {
    10 + i % 9
}

/// `n` paragraphs, each with a size and an alignment of its own.
pub fn paragraphs(n: usize) -> Vec<u8> {
    document(n, true)
}

/// `n` runs in one paragraph, each a piece of the text with a size of its own.
pub fn runs(n: usize) -> Vec<u8> {
    document(n, false)
}

fn le32(v: impl IntoIterator<Item = usize>) -> Vec<u8> {
    v.into_iter().flat_map(|v| (v as u32).to_le_bytes()).collect()
}

/// `n` runs of properties, each over `len` characters, `per_page` on a page (ChpxFkp §2.9.33, PapxFkp
/// §2.9.175). The runs take the properties `props` in turn, and `entry` bytes of a page name those of
/// one run. `first` is the number of the first page. Gives the pages and the list that locates them
/// (PlcBteChpx §2.8.5, PlcBtePapx §2.8.6).
fn property_pages((n, len): (usize, usize), (per_page, entry): (usize, usize), props: &[Vec<u8>], first: usize) -> (Vec<u8>, Vec<u8>) {
    let fc = |run: usize| TEXT_AT + run * len;
    let mut pages = vec![];
    for start in (0..n).step_by(per_page) {
        let end = (start + per_page).min(n);
        let mut page = le32((start..=end).map(fc));
        // The properties are at the page's end, on even offsets.
        let room = props.iter().map(Vec::len).max().unwrap().next_multiple_of(2);
        let offset = |k: usize| PAGE - 2 - room * (k + 1);
        for run in start..end {
            page.push((offset(run % props.len()) / 2) as u8);
            page.resize(page.len() + entry - 1, 0);
        }
        assert!(page.len() <= offset(props.len() - 1), "the runs of a page leave no room for their properties");
        page.resize(PAGE, 0);
        for (k, p) in props.iter().enumerate() {
            page[offset(k)..][..p.len()].copy_from_slice(p);
        }
        page[PAGE - 1] = (end - start) as u8;
        pages.extend(page);
    }
    let count = n.div_ceil(per_page);
    let bounds = (0..count).map(|page| fc(page * per_page)).chain([fc(n)]);
    let list = le32(bounds.chain((0..count).map(|page| first + page)));
    (pages, list)
}

/// A document of `n` parts: a paragraph and a run of characters each, in one piece, or all in one
/// paragraph, each a run and a piece.
fn document(n: usize, each_a_paragraph: bool) -> Vec<u8> {
    // The text, after the file information block.
    let mut wd = vec![0; TEXT_AT];
    for i in 0..n {
        wd.extend(WORD);
        wd.push(if each_a_paragraph || i + 1 == n { b'\r' } else { b' ' });
    }
    wd.resize(wd.len().next_multiple_of(PAGE), 0);

    // sprmCHps (§2.6.1): the size in half points.
    let sizes: Vec<Vec<u8>> = (0..9).map(|i| vec![4, 0x43, 0x4a, size(i) as u8 * 2, 0]).collect();
    let (pages, characters) = property_pages((n, PART), (50, 1), &sizes, wd.len() / PAGE);
    wd.extend(pages);
    // Three words of properties: style 0, then sprmPJc80 (§2.6.2) with left, center or right.
    let alignments: Vec<Vec<u8>> = (0..3).map(|jc| vec![0, 3, 0, 0, 0x03, 0x24, jc, 0]).collect();
    let paragraphs = if each_a_paragraph { (n, PART) } else { (1, n * PART) };
    let (pages, paragraphs) = property_pages(paragraphs, (20, 13), &alignments, wd.len() / PAGE);
    wd.extend(pages);

    // The pieces of the text (Clx §2.9.38): their characters, then where each is stored.
    let (pieces, len) = if each_a_paragraph { (1, n * PART) } else { (n, PART) };
    let mut plc = le32((0..=pieces).map(|i| i * len));
    for i in 0..pieces {
        // Text of 8 bits a character: twice its place, with bit 30 set.
        let fc = ((TEXT_AT + i * len) * 2) as u32 | 0x4000_0000;
        plc.extend([&[0, 0][..], &fc.to_le_bytes(), &[0, 0]].concat());
    }
    let clx = [&[2][..], &(plc.len() as u32).to_le_bytes(), &plc].concat();

    // The file information block (§2.5.1): the text's length, and the place of each list.
    let mut put = |at: usize, bytes: &[u8]| wd[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &[0xec, 0xa5, 0xc1, 0]);
    // The lists are in the stream `1Table` (fWhichTblStm).
    put(10, &[0, 0x02]);
    put(32, &[14, 0]);
    put(62, &[22, 0]);
    put(76, &le32([n * PART]));
    put(152, &[0x5d, 0]);
    let mut table = vec![];
    for (index, list) in [(12, characters), (13, paragraphs), (33, clx)] {
        put(154 + 8 * index, &le32([table.len(), list.len()]));
        table.extend(list);
    }

    let mut file = cfb::CompoundFile::create(std::io::Cursor::new(vec![])).unwrap();
    for (name, bytes) in [("WordDocument", wd), ("1Table", table)] {
        file.create_stream(name).unwrap().write_all(&bytes).unwrap();
    }
    file.flush().unwrap();
    file.into_inner().into_inner()
}
