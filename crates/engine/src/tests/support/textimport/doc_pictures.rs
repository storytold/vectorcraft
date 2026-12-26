/// The shape property that says which BLIP the picture is.
pub(crate) const PIB: (u16, i32) = (0x4104, 1);

/// A picture of the `Data` stream (a PICFAndOfficeArtData), built as \[MS-DOC\] and \[MS-ODRAW\] lay
/// one out.
#[derive(Clone)]
pub(crate) struct Stored {
    /// `mfpf.mm`: 0x64, or 0x66 for a picture that names a linked file, `name`.
    pub(crate) mm: u16,
    pub(crate) name: &'static str,
    /// `dxaGoal` and `dyaGoal`, and `mx` and `my`.
    pub(crate) goal: [i16; 2],
    pub(crate) scale: [u16; 2],
    /// The shape's flags.
    pub(crate) flags: u32,
    /// The properties of its first and its tertiary table.
    pub(crate) props: Vec<(u16, i32)>,
    pub(crate) tertiary: Vec<(u16, i32)>,
    /// Other records of the shape.
    pub(crate) records: Vec<Vec<u8>>,
    /// The BLIPs or FBSEs after the shape.
    pub(crate) files: Vec<Vec<u8>>,
}

impl Stored {
    /// A picture 72 by 36 points of the record `file`.
    pub(crate) fn of(file: Vec<u8>) -> Self {
        Self {
            mm: 0x64,
            name: "",
            goal: [1440, 720],
            scale: [1000, 1000],
            flags: 0,
            props: vec![PIB],
            tertiary: vec![],
            records: vec![],
            files: vec![file],
        }
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let table = |kind: u16, props: &[(u16, i32)]| {
            let entries: Vec<u8> = props.iter().flat_map(|(id, op)| [&id.to_le_bytes()[..], &op.to_le_bytes()].concat()).collect();
            record(props.len() as u16, kind, &entries)
        };
        let shape = record(75, 0xF00A, &[1025u32.to_le_bytes(), self.flags.to_le_bytes()].concat());
        let mut inside = [shape, table(0xF00B, &self.props), self.records.concat()].concat();
        if !self.tertiary.is_empty() {
            inside.extend(table(0xF122, &self.tertiary));
        }
        let name = if self.mm == 0x66 { [&[self.name.len() as u8], self.name.as_bytes()].concat() } else { vec![] };
        let rest = [name, record(0, 0xF004, &inside), self.files.concat()].concat();
        let mut picf = vec![0; 0x44];
        let mut put = |at: usize, bytes: &[u8]| picf[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &(0x44 + rest.len() as u32).to_le_bytes());
        put(4, &[0x44, 0]);
        put(6, &self.mm.to_le_bytes());
        put(28, &self.goal.map(i16::to_le_bytes).concat());
        put(32, &self.scale.map(u16::to_le_bytes).concat());
        [picf, rest].concat()
    }
}

/// A record of \[MS-ODRAW\]: its instance, type and body.
pub(crate) fn record(instance: u16, kind: u16, body: &[u8]) -> Vec<u8> {
    [&(instance << 4).to_le_bytes()[..], &kind.to_le_bytes(), &(body.len() as u32).to_le_bytes(), body].concat()
}

/// The BLIP of an image file: two unique identifiers if `instance` is odd, else one, a tag, and the
/// file.
pub(crate) fn blip(instance: u16, kind: u16, file: &[u8]) -> Vec<u8> {
    let ids = vec![0xAB; 16 + 16 * usize::from(instance & 1)];
    record(instance, kind, &[&ids[..], &[0xFF], file].concat())
}

/// The BLIP of the PNG `file`.
pub(crate) fn png_blip(file: &[u8]) -> Vec<u8> {
    blip(0x6E0, 0xF01E, file)
}

/// The BLIP of a metafile that gives its unpacked size as `size` and holds `stored`, compressed
/// with zlib (`compression` 0) or not (0xFE).
pub(crate) fn metafile_blip((instance, kind): (u16, u16), size: usize, compression: u8, stored: &[u8]) -> Vec<u8> {
    let header = [&(size as u32).to_le_bytes()[..], &[0; 24], &(stored.len() as u32).to_le_bytes(), &[compression, 0xFE]].concat();
    record(instance, kind, &[&[0xAB; 16][..], &header, stored].concat())
}

pub(crate) const EMF: (u16, u16) = (0x3D4, 0xF01A);
pub(crate) const WMF: (u16, u16) = (0x216, 0xF01B);

pub(crate) fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut packed = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    packed.write_all(bytes).unwrap();
    packed.finish().unwrap()
}

/// A metafile 60 by 40 points with one rectangle.
pub(crate) fn metafile(kind: vectorcraft_metafile::Kind) -> Vec<u8> {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    vectorcraft_metafile::export(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 60.0, 40.0), kind).unwrap().bytes
}

/// A shape with the identifier `id`, the flags `flags`, the properties `props` and the data `held` of
/// those whose value is its size.
pub(crate) fn shape(id: u32, flags: u32, props: &[(u16, i32)], held: &[u8]) -> Vec<u8> {
    let entries: Vec<u8> = props.iter().flat_map(|(id, op)| [&id.to_le_bytes()[..], &op.to_le_bytes()].concat()).collect();
    let table = record(props.len() as u16, 0xF00B, &[&entries[..], held].concat());
    record(0, 0xF004, &[record(75, 0xF00A, &[id.to_le_bytes(), flags.to_le_bytes()].concat()), table].concat())
}

/// The shape `shape` with the record `more` after its own.
pub(crate) fn with_record(shape: &[u8], more: &[u8]) -> Vec<u8> {
    record(0, 0xF004, &[&shape[8..], more].concat())
}

/// The shape `shape` in a group, where it has the rectangle `rect`: its left, top, right and bottom.
pub(crate) fn member(shape: &[u8], rect: [i32; 4]) -> Vec<u8> {
    with_record(shape, &record(0, 0xF00F, &rect.map(i32::to_le_bytes).concat()))
}

/// The group that the shape `stands` stands for, whose coordinates are those of the rectangle `units`,
/// with the shapes and groups `members`.
pub(crate) fn group(stands: &[u8], units: [i32; 4], members: &[Vec<u8>]) -> Vec<u8> {
    let first = with_record(stands, &record(0, 0xF009, &units.map(i32::to_le_bytes).concat()));
    record(0, 0xF003, &[first, members.concat()].concat())
}

/// The OfficeArtContent of a document whose drawings share the files `store`: one of the headers and
/// footers with a shape that has the identifier 1025, then the main text's with `shapes`.
pub(crate) fn drawing(store: &[Vec<u8>], shapes: &[Vec<u8>]) -> Vec<u8> {
    drawings(store, &[shape(1025, 0, &[(0x4104, 9)], &[])], shapes)
}

/// The OfficeArtContent of a document whose drawings share the files `store`: the one of the headers
/// and footers with the shapes `headers`, then the main text's with `shapes`.
fn drawings(store: &[Vec<u8>], headers: &[Vec<u8>], shapes: &[Vec<u8>]) -> Vec<u8> {
    let of = |shapes: &[Vec<u8>]| {
        // The group of all shapes, whose first shape stands for it.
        let all = record(0, 0xF003, &[shape(1024, 5, &[], &[]), shapes.concat()].concat());
        record(0, 0xF002, &[record(1, 0xF008, &[0; 8]), all].concat())
    };
    let files = record(store.len() as u16, 0xF001, &store.concat());
    let all = record(0, 0xF000, &[record(0, 0xF006, &[0; 16]), files].concat());
    [all, vec![1], of(headers), vec![0], of(shapes)].concat()
}
