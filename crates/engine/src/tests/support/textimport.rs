fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

/// The bytes of the Prls `prls`: each sprm and its operand.
fn prls(prls: &[(u16, &[u8])]) -> Vec<u8> {
    prls.iter().flat_map(|(sprm, op)| sprm.to_le_bytes().into_iter().chain(op.iter().copied())).collect()
}

/// A style of a [`Word97`] document: its kind (1 paragraph, 2 character), the style it is based
/// on, and its paragraph and character properties.
type Word97Style = (u16, u16, Vec<u8>, Vec<u8>);

/// A Word 97-2003 document, built as \[MS-DOC\] lays one out: a file information block, the main
/// text's pieces stored last first, one property page per run of up to 16 character or paragraph
/// property runs, the piece table, style sheet and font table in the table stream, all in a
/// compound file.
#[derive(Default)]
struct Word97 {
    /// The main text's pieces: their text and whether it is stored compressed.
    pieces: Vec<(&'static str, bool)>,
    /// The pieces' own properties (`Pcd.prm`), by piece; 0 for the ones past the end.
    prms: Vec<u16>,
    /// The lists of properties the Clx holds (`RgPrc`), which a Prm1 names.
    prcs: Vec<Vec<u8>>,
    /// Character properties of characters `start..end`.
    chpx: Vec<(u32, u32, Vec<u8>)>,
    /// The character properties of character `cp`, instead of `chpx`'s.
    chpx_fn: Option<fn(u32) -> Vec<u8>>,
    /// The paragraph style and properties of the paragraph whose mark is character `cp`; a
    /// character's paragraph is the first one whose mark is at or after it.
    papx: Vec<(u32, u16, Vec<u8>)>,
    /// The styles by istd; None: an empty slot.
    styles: Vec<Option<Word97Style>>,
    /// A style count `Stshif.cstd` to write instead of the styles'.
    cstd: Option<u16>,
    fonts: Vec<&'static str>,
    /// The fonts of `fonts` with the symbol character set.
    symbol_fonts: Vec<usize>,
    /// FibBase's flags and `nFib` (0: 0x00C1).
    flags: u16,
    nfib: u16,
    /// The table stream is `0Table` (else `1Table`).
    zero_table: bool,
    /// `ccpFtn`, `ccpHdd`, `ccpAtn`, `ccpEdn`, `ccpTxbx` and `ccpHdrTxbx`.
    stories: [u32; 6],
    /// The main text's length, when other stories follow it in the pieces.
    ccp_text: Option<u32>,
    /// The PlcftxbxTxt's character positions, and `fReusable` and `lid` of its FTXBXSs.
    box_cps: Vec<u32>,
    boxes: Vec<(u16, u32)>,
    /// The PlcfSpa: each shape's anchor and identifier.
    anchors: Vec<(u32, u32)>,
    /// Bytes written at the end of the PlcfSpa, which is these bytes alone when there are no anchors.
    anchors_tail: Vec<u8>,
    /// The references of the footnotes and of the endnotes (PlcffndRef, PlcfendRef): their CPs, and
    /// whether each is numbered automatically (aFtnIdx, aEndIdx).
    note_refs: [Vec<(u32, u16)>; 2],
    /// The character positions of the PlcffndTxt and of the PlcfendTxt.
    note_cps: [Vec<u32>; 2],
    /// The Plcfhdd's character positions.
    header_cps: Vec<u32>,
    /// The sections' properties, one section or more when the document has headers; None: the
    /// default ones (`fcSepx` 0xFFFFFFFF).
    sections: Vec<Option<Vec<u8>>>,
    /// The character positions the sections start at, instead of 0, 1, 2 and so on; one more is where
    /// the last section ends, instead of the main text's end.
    section_cps: Vec<u32>,
    /// A place of every section's properties to write instead of theirs.
    fc_sepx: Option<u32>,
    /// Even pages have their own headers and footers.
    facing: bool,
    /// The document's properties (Dop), instead of ones that say only whether it is `facing`.
    dop: Option<Vec<u8>>,
    /// `nFibNew` (0: none).
    nfib_new: u16,
    /// The PlcfHdrtxbxTxt's character positions, `fReusable` and `lid` of its FTXBXSs, and the
    /// header document's PlcfSpa.
    header_box_cps: Vec<u32>,
    header_boxes: Vec<(u16, u32)>,
    header_anchors: Vec<(u32, u32)>,
    /// The rectangle of each of `anchors` and then of `header_anchors`, in twips: its left, top, right
    /// and bottom. Zeros past the end.
    rects: Vec<[i32; 4]>,
    /// The OfficeArtContent, which holds the shapes of the anchors; empty: there is none.
    drawing: Vec<u8>,
    /// The PlfLst, the LVLs that follow it, which its size doesn't count, and the PlfLfo; empty: there is
    /// none.
    lists: Vec<u8>,
    list_levels: Vec<u8>,
    list_overrides: Vec<u8>,
    /// Bytes the WordDocument stream holds from its byte 900 on (904 with an `nfib_new`).
    delayed: Vec<u8>,
    /// Characters `ccpText` gives beyond the pieces.
    ccp_extra: u32,
    /// A Clx to write instead of the pieces'.
    clx: Option<Vec<u8>>,
    /// Changes the character properties' bin table: its file positions, then its page numbers.
    chpx_bin: Option<fn(&mut Vec<u32>)>,
    /// The `Data` stream, which holds the pictures; empty: there is none.
    data: Vec<u8>,
}

/// One 512-byte property page of `runs` (file positions and properties), written to `wd`; its
/// page number.
fn property_page(runs: &[(u32, u32, Vec<u8>)], papx: bool, wd: &mut Vec<u8>) -> u32 {
    let mut page = [0u8; 512];
    let n = runs.len();
    for (i, r) in runs.iter().enumerate() {
        page[4 * i..4 * i + 4].copy_from_slice(&r.0.to_le_bytes());
    }
    page[4 * n..4 * n + 4].copy_from_slice(&runs[n - 1].1.to_le_bytes());
    let mut top = 511;
    for (i, (_, _, props)) in runs.iter().enumerate() {
        let blob = match (papx, props.len() % 2) {
            (false, _) if props.is_empty() => continue,
            (false, _) => [vec![props.len() as u8], props.clone()].concat(),
            // PapxInFkp: cb with 2 × cb − 1 bytes, or 0 and cb′ with 2 × cb′ bytes.
            (true, 1) => [vec![props.len().div_ceil(2) as u8], props.clone()].concat(),
            (true, _) => [vec![0, (props.len() / 2) as u8], props.clone()].concat(),
        };
        top = (top - blob.len()) & !1;
        page[top..top + blob.len()].copy_from_slice(&blob);
        page[4 * (n + 1) + if papx { 13 * i } else { i }] = (top / 2) as u8;
    }
    page[511] = n as u8;
    wd.resize(wd.len().div_ceil(512) * 512, 0);
    let pn = (wd.len() / 512) as u32;
    wd.extend(page);
    pn
}

impl Word97 {
    /// The lists of the footnotes and of the endnotes, for each kind that has references: its
    /// references and its text, by the FIB pairs that locate them.
    fn note_lists(&self, ccp_text: u32) -> Vec<(usize, Vec<u8>)> {
        let kinds = self.note_refs.iter().zip(&self.note_cps).zip([2, 46]).filter(|((refs, _), _)| !refs.is_empty());
        kinds
            .flat_map(|((refs, cps), index)| {
                let places = refs.iter().map(|r| r.0).chain([ccp_text]).flat_map(u32::to_le_bytes);
                let list = places.chain(refs.iter().flat_map(|r| r.1.to_le_bytes())).collect();
                [(index, list), (index + 1, cps.iter().flat_map(|cp| cp.to_le_bytes()).collect())]
            })
            .collect()
    }

    /// The lists of the text boxes and of their anchors, the main text's and the headers' and
    /// footers', for the ones the document has, by the FIB pairs that locate them.
    fn box_lists(&self, ccp_text: u32) -> Vec<(usize, Vec<u8>)> {
        let boxes = [(56, &self.box_cps, &self.boxes), (58, &self.header_box_cps, &self.header_boxes)];
        let boxes = boxes.into_iter().filter(|(_, cps, _)| !cps.is_empty()).map(|(index, cps, boxes)| {
            let mut part: Vec<u8> = cps.iter().flat_map(|cp| cp.to_le_bytes()).collect();
            for (reusable, shape) in boxes {
                part.extend([&[0; 8][..], &reusable.to_le_bytes(), &[0; 4], &shape.to_le_bytes(), &[0; 4]].concat());
            }
            (index, part)
        });
        let none = vec![];
        // The place in `rects` of the first rectangle of each list is last.
        let anchors = [(40, &self.anchors, ccp_text, &self.anchors_tail, 0), (41, &self.header_anchors, self.stories[1], &none, self.anchors.len())];
        let anchors = anchors.into_iter().filter(|(_, anchors, _, tail, _)| !anchors.is_empty() || !tail.is_empty());
        let anchors = anchors.map(|(index, anchors, end, tail, rects)| {
            let last = (!anchors.is_empty()).then_some(end);
            let mut part: Vec<u8> = anchors.iter().map(|a| a.0).chain(last).flat_map(u32::to_le_bytes).collect();
            for (i, (_, shape)) in anchors.iter().enumerate() {
                let rect = self.rects.get(rects + i).copied().unwrap_or_default().map(i32::to_le_bytes).concat();
                part.extend([&shape.to_le_bytes()[..], &rect, &[0; 6]].concat());
            }
            part.extend(tail);
            (index, part)
        });
        boxes.chain(anchors).collect()
    }

    /// The Plcfhdd, the PlcfSed and the Dop, for the ones the document has, by the FIB pairs that
    /// locate them; the sections' properties are written to `wd`.
    fn header_lists(&self, ccp_text: u32, wd: &mut Vec<u8>) -> Vec<(usize, Vec<u8>)> {
        let mut lists = vec![];
        if !self.header_cps.is_empty() {
            lists.push((11, self.header_cps.iter().flat_map(|cp| cp.to_le_bytes()).collect()));
        }
        if !self.sections.is_empty() {
            let starts = if self.section_cps.is_empty() { (0..self.sections.len() as u32).collect() } else { self.section_cps.clone() };
            let cps = starts.into_iter().chain([ccp_text]).take(self.sections.len() + 1);
            let mut sections: Vec<u8> = cps.flat_map(u32::to_le_bytes).collect();
            let mut last: Option<(&Vec<u8>, u32)> = None;
            for properties in &self.sections {
                let at = match (properties, last) {
                    (None, _) => u32::MAX,
                    // The same properties as the last ones are stored once.
                    (Some(properties), Some((p, at))) if p == properties => at,
                    (Some(properties), _) => {
                        let at = wd.len() as u32;
                        wd.extend((properties.len() as u16).to_le_bytes());
                        wd.extend(properties);
                        last = Some((properties, at));
                        at
                    }
                };
                sections.extend([&[0; 2][..], &self.fc_sepx.unwrap_or(at).to_le_bytes(), &[0; 6]].concat());
            }
            lists.push((6, sections));
        }
        let facing = self.facing.then(|| vec![1, 0, 0, 0]);
        lists.extend(self.dop.clone().or(facing).map(|dop| (31, dop)));
        lists
    }

    /// The style sheet, with each style's paragraph and character properties.
    fn style_sheet(&self) -> Vec<u8> {
        let mut stsh = words(&[18, self.cstd.unwrap_or(self.styles.len() as u16), 10, 1, 0, 15, 0, 0, 0, 0]);
        for (istd, s) in self.styles.iter().enumerate() {
            let Some((stk, base, papx, chpx)) = s else {
                stsh.extend([0, 0]);
                continue;
            };
            let upx = |bytes: Vec<u8>| [words(&[bytes.len() as u16]), bytes.clone(), vec![0; bytes.len() % 2]].concat();
            let grlpupx = match stk {
                1 => [upx([(istd as u16).to_le_bytes().to_vec(), papx.clone()].concat()), upx(chpx.clone())].concat(),
                _ => upx(chpx.clone()),
            };
            let cupx = if *stk == 1 { 2 } else { 1 };
            let mut std = words(&[0x0FFE, stk | (base << 4), cupx | (0x0FFF << 4), 0, 0, 1, u16::from(b'S'), 0]);
            std.extend(grlpupx);
            let len = std.len() as u16;
            std[6..8].copy_from_slice(&len.to_le_bytes());
            stsh.extend(len.to_le_bytes());
            stsh.extend(std);
        }
        stsh
    }

    fn build(&self) -> Vec<u8> {
        // The file information block, with fibRgCswNew's two values when it has them.
        let mut wd = vec![0u8; if self.nfib_new == 0 { 900 } else { 904 }];
        wd.extend(&self.delayed);
        let mut stored = vec![0u32; self.pieces.len()];
        for (i, (text, compressed)) in self.pieces.iter().enumerate().rev() {
            stored[i] = wd.len() as u32;
            if *compressed {
                wd.extend(text.chars().map(|c| match c {
                    '“' => 0x93,
                    '”' => 0x94,
                    c => u8::try_from(u32::from(c)).unwrap(),
                }));
            } else {
                // U+FFFF and U+FFFE stand for the high surrogate 0xD800 and the low surrogate 0xDE00
                // on their own.
                let unit = |u| match u {
                    0xFFFF => 0xD800,
                    0xFFFE => 0xDE00,
                    u => u,
                };
                wd.extend(text.encode_utf16().map(unit).flat_map(u16::to_le_bytes));
            }
        }
        // Each character's file position and size, in character order.
        let mut chars: Vec<(u32, u32)> = vec![];
        for ((text, compressed), &at) in self.pieces.iter().zip(&stored) {
            let w = if *compressed { 1 } else { 2 };
            chars.extend((0..text.encode_utf16().count() as u32).map(|k| (at + k * w, w)));
        }
        let chpx_of = |cp: u32| match self.chpx_fn {
            Some(f) => (0u32, f(cp)),
            None => (0u32, self.chpx.iter().rev().find(|(s, e, _)| (*s..*e).contains(&cp)).map(|r| r.2.clone()).unwrap_or_default()),
        };
        let papx_of = |cp: u32| {
            let p = self.papx.iter().filter(|(mark, _, _)| *mark >= cp).min_by_key(|(mark, _, _)| *mark);
            p.map_or((u32::MAX, vec![0, 0]), |(mark, istd, g)| (*mark, [istd.to_le_bytes().to_vec(), g.clone()].concat()))
        };
        let mut bins = vec![];
        for (papx, of) in [(false, &chpx_of as &dyn Fn(u32) -> (u32, Vec<u8>)), (true, &papx_of)] {
            let mut runs: Vec<(u32, u32, u32, Vec<u8>)> = vec![];
            for (cp, &(fc, w)) in chars.iter().enumerate() {
                let (key, props) = of(cp as u32);
                match runs.last_mut() {
                    Some((_, end, k, p)) if *end == fc && *k == key && *p == props => *end = fc + w,
                    _ => runs.push((fc, fc + w, key, props)),
                }
            }
            // Pages of contiguous runs, 16 at most, in file order.
            runs.sort_by_key(|r| r.0);
            let mut groups: Vec<Vec<(u32, u32, Vec<u8>)>> = vec![];
            for (start, end, _, props) in runs {
                match groups.last_mut() {
                    Some(g) if g.len() < 16 && g.last().unwrap().1 == start => g.push((start, end, props)),
                    _ => groups.push(vec![(start, end, props)]),
                }
            }
            let mut fcs: Vec<u32> = groups.iter().map(|g| g[0].0).collect();
            fcs.extend(groups.last().map(|g| g.last().unwrap().1));
            let pns: Vec<u32> = groups.iter().map(|g| property_page(g, papx, &mut wd)).collect();
            let mut bin = [fcs, pns].concat();
            if let Some(edit) = self.chpx_bin.filter(|_| !papx) {
                edit(&mut bin);
            }
            bins.push(bin.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>());
        }
        let mut cps = vec![0u32];
        for (text, _) in &self.pieces {
            cps.push(cps.last().unwrap() + text.encode_utf16().count() as u32);
        }
        let prms = self.prms.iter().copied().chain(std::iter::repeat(0));
        let pcds = self.pieces.iter().zip(&stored).zip(prms).flat_map(|(((_, compressed), &at), prm)| {
            let fc = if *compressed { (at * 2) | 0x4000_0000 } else { at };
            [&[0u8, 0][..], &fc.to_le_bytes(), &prm.to_le_bytes()].concat()
        });
        let plc: Vec<u8> = cps.iter().flat_map(|c| c.to_le_bytes()).chain(pcds).collect();
        let prcs = self.prcs.iter().flat_map(|p| [&[0x01][..], &(p.len() as u16).to_le_bytes(), p].concat());
        let clx = self.clx.clone().unwrap_or_else(|| prcs.chain([vec![0x02], (plc.len() as u32).to_le_bytes().to_vec(), plc].concat()).collect());
        let stsh = self.style_sheet();
        let mut ffn = words(&[self.fonts.len() as u16, 0]);
        for (i, name) in self.fonts.iter().enumerate() {
            let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
            ffn.push((39 + 2 * units.len()) as u8);
            // The family, the weight and the character set, then the rest.
            ffn.extend([0, 0, 0, if self.symbol_fonts.contains(&i) { 2 } else { 0 }]);
            ffn.extend([0u8; 35]);
            ffn.extend(words(&units));
        }
        let mut table = vec![];
        let mut pairs = vec![(0u32, 0u32); 0x5D];
        for (index, part) in [(1, stsh), (12, bins[0].clone()), (13, bins[1].clone()), (15, ffn), (33, clx)] {
            pairs[index] = (table.len() as u32, part.len() as u32);
            table.extend(part);
        }
        let ccp_text = self.ccp_text.unwrap_or(chars.len() as u32) + self.ccp_extra;
        let lists = [self.box_lists(ccp_text), self.header_lists(ccp_text, &mut wd), self.note_lists(ccp_text)];
        for (index, part) in lists.into_iter().flatten() {
            pairs[index] = (table.len() as u32, part.len() as u32);
            table.extend(part);
        }
        if !self.drawing.is_empty() {
            pairs[50] = (table.len() as u32, self.drawing.len() as u32);
            table.extend(&self.drawing);
        }
        for (index, part, after) in [(73, &self.lists, &self.list_levels), (74, &self.list_overrides, &Vec::new())] {
            if !part.is_empty() {
                pairs[index] = (table.len() as u32, part.len() as u32);
                table.extend(part);
                table.extend(after);
            }
        }
        let mut put = |at: usize, bytes: &[u8]| wd[at..at + bytes.len()].copy_from_slice(bytes);
        let flags = self.flags | if self.zero_table { 0 } else { 0x0200 };
        put(0, &words(&[0xA5EC, if self.nfib == 0 { 0x00C1 } else { self.nfib }]));
        put(10, &words(&[flags, 0x00BF]));
        put(32, &words(&[14]));
        put(62, &words(&[22]));
        put(76, &ccp_text.to_le_bytes());
        for (i, n) in [4, 5, 7, 8, 9, 10].into_iter().zip(self.stories) {
            put(64 + 4 * i, &n.to_le_bytes());
        }
        put(152, &words(&[0x5D]));
        for (i, (fc, lcb)) in pairs.iter().enumerate() {
            put(154 + 8 * i, &[fc.to_le_bytes(), lcb.to_le_bytes()].concat());
        }
        if self.nfib_new != 0 {
            put(898, &words(&[2, self.nfib_new]));
        }
        let mut streams = vec![("WordDocument", wd.as_slice()), (if self.zero_table { "0Table" } else { "1Table" }, &table)];
        if !self.data.is_empty() {
            streams.push(("Data", &self.data));
        }
        compound_file(&streams)
    }
}

include!("textimport/compound_file.rs");

/// The bytes of `values`, each as a 16-bit little-endian word.
fn words(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The Prm1 of list `igrpprl` of the Clx.
fn prm1(igrpprl: u16) -> u16 {
    (igrpprl << 1) | 1
}
