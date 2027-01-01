use super::ops::max_data;
use super::{DictRef, ImageBlob, Key, Obj, PsError, Rc, RefCell, Res, find, hex_decode, jpeg_components, ps, ps_err};
use craft_stream_codecs::{CcittErrorKind, CcittParams};

/// A file object: the program itself, or data a filter decoded.
#[derive(Debug)]
pub(crate) enum Stream {
    Current,
    /// Filters over the data the program reads, decoded when first read, from the file they were
    /// made over: a file being run (`from`), or else the program's own file.
    Pending {
        chain: Vec<Filter>,
        from: Option<Rc<RefCell<Stream>>>,
    },
    Buf {
        data: Vec<u8>,
        pos: usize,
        /// The samples are 8-bit gray, RGB or CMYK (1, 3 or 4 channels) whatever the image's
        /// color space: a decoded JPEG.
        rgb: Option<u8>,
    },
}

pub(super) fn io<T>(at: &str) -> Res<T> {
    ps_err("ioerror", at)
}

/// The work a run of a filter did that neither its source nor its result shows, for the caller to
/// count.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cost {
    /// The bytes it had made, whether or not it went on to fail.
    pub(super) made: usize,
    /// The other work, as the bytes that would take as long.
    pub(super) searched: usize,
    /// Whether the data ended with its source, without an end of its own: it may be cut short there.
    /// Data that also ends there without an error says so by the bytes it used.
    pub(super) cut: bool,
}

/// The bytes `RunLengthDecode` makes of `raw`, and how many it read.
fn run_length(raw: &[u8], cost: &mut Cost) -> Res<(Vec<u8>, usize)> {
    let mut out = vec![];
    let used = run_length_into(raw, &mut out);
    cost.made = out.len();
    // Its only error besides the limit is a run that goes on past `raw`.
    cost.cut = matches!(used, Err(PsError::Ps(..)));
    Ok((out, used?))
}

/// The bytes `RunLengthDecode` makes of `raw` added to `out`, and how many it read.
fn run_length_into(raw: &[u8], out: &mut Vec<u8>) -> Res<usize> {
    let mut i = 0;
    while let Some(&n) = raw.get(i) {
        i += 1;
        match n {
            128 => break,
            0..=127 => {
                let len = usize::from(n) + 1;
                out.extend_from_slice(raw.get(i..i + len).ok_or(PsError::Ps("ioerror", "RunLengthDecode".into()))?);
                i += len;
            }
            _ => {
                let b = *raw.get(i).ok_or(PsError::Ps("ioerror", "RunLengthDecode".into()))?;
                i += 1;
                out.extend(std::iter::repeat_n(b, 257 - usize::from(n)));
            }
        }
        if out.len() > max_data() {
            return Err(PsError::Limit("decoded data is too large"));
        }
    }
    Ok(i)
}

/// zlib data inflated, and how many bytes of `raw` it took.
fn flate(raw: &[u8], cost: &mut Cost) -> Res<(Vec<u8>, usize)> {
    let mut z = flate2::Decompress::new(true);
    let mut out = Vec::with_capacity(raw.len().saturating_mul(3).min(max_data()));
    loop {
        let before = (z.total_in(), z.total_out());
        if out.capacity() - out.len() < 64 * 1024 {
            out.reserve(256 * 1024);
        }
        let input = raw.get(z.total_in() as usize..).unwrap_or_default();
        let status = z.decompress_vec(input, &mut out, flate2::FlushDecompress::None);
        cost.made = out.len();
        let status = status.map_err(|_| PsError::Ps("ioerror", "FlateDecode".into()))?;
        if out.len() > max_data() {
            return Err(PsError::Limit("decoded data is too large"));
        }
        match status {
            flate2::Status::StreamEnd => break,
            _ if (z.total_in(), z.total_out()) == before => break,
            _ => {}
        }
    }
    Ok((out, z.total_in() as usize))
}

/// LZW data (`EarlyChange` 1) decoded, and how many bytes of `raw` it took.
fn lzw(raw: &[u8], cost: &mut Cost) -> Res<(Vec<u8>, usize)> {
    let mut out = vec![];
    let used = lzw_into(raw, &mut |bytes| {
        out.extend_from_slice(bytes);
        if out.len() > max_data() {
            return Err(PsError::Limit("decoded data is too large"));
        }
        Ok(())
    });
    cost.made = out.len();
    Ok((out, used?))
}

/// LZW data (`EarlyChange` 1) decoded into `sink` as it goes, and how many bytes of `raw` it
/// took.
fn lzw_into(raw: &[u8], sink: &mut dyn FnMut(&[u8]) -> Res) -> Res<usize> {
    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    table.push(vec![]);
    table.push(vec![]);
    let mut prev: Option<Vec<u8>> = None;
    let (mut acc, mut bits, mut width, mut i) = (0u32, 0u32, 9u32, 0usize);
    loop {
        while bits < width {
            let Some(&b) = raw.get(i) else { return Ok(i) };
            i += 1;
            acc = (acc << 8) | u32::from(b);
            bits += 8;
        }
        let code = ((acc >> (bits - width)) & ((1 << width) - 1)) as usize;
        bits -= width;
        match code {
            256 => {
                table.truncate(258);
                width = 9;
                prev = None;
            }
            257 => return Ok(i),
            _ => {
                let entry = match (table.get(code), &prev) {
                    (Some(e), _) if !e.is_empty() => e.clone(),
                    (_, Some(p)) if code == table.len() => {
                        let mut e = p.clone();
                        e.extend(p.first());
                        e
                    }
                    _ => return io("LZWDecode"),
                };
                sink(&entry)?;
                if let Some(mut p) = prev.take()
                    && table.len() < 4096
                {
                    p.extend(entry.first());
                    table.push(p);
                }
                width = match table.len() + 1 {
                    n if n >= 2048 => 12,
                    n if n >= 1024 => 11,
                    n if n >= 512 => 10,
                    _ => 9,
                };
                prev = Some(entry);
            }
        }
    }
}

/// zlib data inflated into `sink` as it goes (64 KiB at a time), and how many bytes of `raw` it
/// took.
fn flate_into(raw: &[u8], sink: &mut dyn FnMut(&[u8]) -> Res) -> Res<usize> {
    let mut z = flate2::Decompress::new(true);
    let mut scratch = vec![0u8; 64 * 1024];
    loop {
        let before = (z.total_in(), z.total_out());
        let input = raw.get(usize::try_from(z.total_in()).unwrap_or(usize::MAX)..).unwrap_or_default();
        let status = z.decompress(input, &mut scratch, flate2::FlushDecompress::None).map_err(|_| PsError::Ps("ioerror", "FlateDecode".into()))?;
        let made = usize::try_from(z.total_out() - before.1).unwrap_or(0);
        sink(scratch.get(..made).unwrap_or_default())?;
        match status {
            flate2::Status::StreamEnd => break,
            _ if (z.total_in(), z.total_out()) == before => break,
            _ => {}
        }
    }
    Ok(usize::try_from(z.total_in()).unwrap_or(raw.len()))
}

/// Data compressed with filter `f` (`FlateDecode` or `LZWDecode` without a predictor) decoded
/// into `sink` as it goes, and how many bytes of `raw` it took; `None` for other filters.
pub(super) fn decode_into(f: &Filter, raw: &[u8], sink: &mut dyn FnMut(&[u8]) -> Res) -> Option<Res<usize>> {
    match &*f.name {
        _ if f.predictor.is_some() => None,
        "FlateDecode" => Some(flate_into(raw, sink)),
        "LZWDecode" => Some(lzw_into(raw, sink)),
        _ => None,
    }
}

/// How many bytes of `raw` filter `f` would read, found without keeping what it decodes, for
/// data whose decoded form is too large to hold: compressed data (`FlateDecode`, `LZWDecode`,
/// `RunLengthDecode`) is decoded and dropped as it goes, a JPEG ends at its end-of-image
/// marker, as [`dct`] reads it. `None` for other filters, data that can't be decoded, or data
/// that decodes to more than `most` bytes (what the caller's operation budget still pays for).
/// With it, how many bytes were decoded on the way, for the caller to charge: measuring costs
/// the work of decoding, so a program that measures the same data in a loop has to end.
/// The last result says whether a JPEG marker or the rest of a run could follow `raw`.
pub(super) fn encoded_len(f: &Filter, raw: &[u8], most: usize) -> (Option<usize>, usize, bool) {
    let mut decoded = 0usize;
    let mut count = |bytes: &[u8]| -> Res {
        decoded = decoded.saturating_add(bytes.len());
        if decoded > most {
            return Err(PsError::Limit("the program runs too long"));
        }
        Ok(())
    };
    let used = match &*f.name {
        "FlateDecode" => flate_into(raw, &mut count).ok(),
        "LZWDecode" => lzw_into(raw, &mut count).ok(),
        "RunLengthDecode" => {
            let mut i = 0usize;
            while let Some(&n) = raw.get(i) {
                i += match n {
                    128 => return (Some(i + 1), 0, false),
                    0..=127 => 2 + usize::from(n),
                    _ => 2,
                };
            }
            return (Some(raw.len()), 0, i > raw.len());
        }
        "DCTDecode" => {
            let end = find(raw, &[0xFF, 0xD9]);
            return (Some(end.map_or(raw.len(), |e| e + 2)), 0, end.is_none());
        }
        _ => None,
    };
    (used, decoded, false)
}

/// Most pixels a DCTDecode JPEG may have: twice the most an image is read with, so every image that
/// was read before is still read.
const MAX_DCT_PIXELS: u64 = 1 << 27;

/// A JPEG's pixels (gray, RGB or CMYK, 8 bits) with its channel count, and how many bytes of
/// `raw` it took. A CMYK JPEG gives its samples as stored, for the image's Decode array to read
/// (Adobe's CMYK JPEGs store them inverted, which a Decode array of `[1 0 1 0 1 0 1 0]` undoes).
fn dct(raw: &[u8], cost: &mut Cost) -> Res<(Vec<u8>, usize, u8)> {
    let end = find(raw, &[0xFF, 0xD9]).map(|e| e + 2);
    cost.cut = end.is_none();
    let end = end.unwrap_or(raw.len());
    let jpeg = raw.get(..end).unwrap_or_default();
    // The header's size is checked before either decoder allocates for it (a progressive JPEG keeps
    // its coefficients besides its output).
    let size = image::ImageReader::with_format(std::io::Cursor::new(jpeg), image::ImageFormat::Jpeg).into_dimensions();
    let pixels = size.map_or(0, |(w, h)| u64::from(w) * u64::from(h));
    if pixels > MAX_DCT_PIXELS {
        return Err(PsError::Limit("decoded data is too large"));
    }
    // A decoder doesn't say how far it came before it failed: all of the image.
    cost.made = usize::try_from(pixels * 4).unwrap_or(usize::MAX);
    // `cmyk` gives the ink amounts of inverted samples: inverted back, they are the samples.
    if jpeg_components(jpeg) == Some(4)
        && let Some(inks) = ImageBlob::new("image/jpeg", jpeg.to_vec()).try_cmyk().map_err(|_| PsError::Limit("decoded data is too large"))?
    {
        return Ok((inks.data.into_iter().map(|v| 255 - v).collect(), end, 4));
    }
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).map_err(|_| PsError::Ps("ioerror", "DCTDecode".into()))?;
    if img.color().channel_count() == 1 { Ok((img.into_luma8().into_raw(), end, 1)) } else { Ok((img.into_rgb8().into_raw(), end, 3)) }
}

/// CCITT fax data (ITU-T T.4 Group 3, one- or two-dimensional, and T.6 Group 4) decoded to rows
/// of 1-bit samples, each padded to a whole byte, and how many bytes of `raw` it took. With
/// `EndOfBlock` the rows end at the end-of-block code (EOFB, or RTC in Group 3) regardless of
/// `Rows`; without it they end after `Rows` rows, or at the end of the data when `Rows` is 0.
/// Damaged data ends the rows: those decoded before it are kept, and damage in the first row is an
/// `ioerror`. Rows that would take more than [`max_data`] bytes are refused.
fn fax(raw: &[u8], settings: CcittParams, cost: &mut Cost) -> Res<(Vec<u8>, usize)> {
    let row = (settings.columns as usize).div_ceil(8).max(1);
    let most = u32::try_from(max_data() / row).unwrap_or(u32::MAX);
    if !settings.end_of_block && settings.rows > i64::from(most) {
        return Err(PsError::Limit("decoded data is too large"));
    }
    // Without a row count that ends the data, a row past `most` shows that the data is too large.
    let rows = if settings.end_of_block || settings.rows == 0 { most.saturating_add(1) } else { settings.rows as u32 };
    // With `EndOfBlock` the rows end at the end-of-block code, whatever `Rows` says.
    let params = if settings.end_of_block { CcittParams { rows: 0, ..settings } } else { settings };
    // The decoder reads the RTC of Group 3 two-dimensional data as rows: it gets the data before it.
    let rtc = if settings.k > 0 && settings.end_of_block {
        let found = rtc(raw);
        // The search reads bit by bit, to the end of the data when there is no RTC.
        cost.searched = found.map_or(raw.len(), |(_, end)| end).saturating_mul(8);
        cost.cut = found.is_none();
        found
    } else {
        None
    };
    let data = rtc.and_then(|(cut, _)| raw.get(..cut)).unwrap_or(raw);
    let out = craft_stream_codecs::decode_ccitt_raw(data, &params, rows).map_err(|_| PsError::Limit("decoded data is too large"))?;
    cost.made = out.data.len();
    cost.cut |= rtc.is_none() && out.error == Some(CcittErrorKind::UnexpectedEof);
    // One bit can make a row, and a narrow row is one byte: each row counts as one operation.
    cost.searched = cost.searched.saturating_add((out.rows_decoded as usize).saturating_mul(64));
    if out.rows_decoded > most {
        return Err(PsError::Limit("decoded data is too large"));
    }
    // Damaged data ends the rows: those decoded before it are kept, and damage in the first row
    // is an `ioerror`.
    if out.error.is_some() && out.rows_decoded == 0 {
        // What follows an invalid code doesn't mend the first row. Damage in a later row still
        // leaves the end-of-block code to find.
        cost.cut &= out.error != Some(CcittErrorKind::InvalidData);
        return io("CCITTFaxDecode");
    }
    Ok((out.data, rtc.map_or(out.bytes_consumed, |(_, end)| end)))
}

/// The RTC that ends Group 3 two-dimensional data (six EOLs, each followed by a 1 tag bit, ITU-T
/// T.4 §4.2.4): the byte that holds the 1 bit of its first EOL, and the byte after its last tag
/// bit. The first EOL with a 1 tag bit that another EOL follows starts it.
fn rtc(raw: &[u8]) -> Option<(usize, usize)> {
    let bits = raw.len().saturating_mul(8);
    let bit = |i: usize| raw.get(i / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0);
    let zeros = |i: usize| (i..bits).take_while(|j| !bit(*j)).count();
    // An EOL (its fill bits first) and a 1 tag bit from `i`: the EOL's 1 bit and where they end.
    let eol = |i: usize| {
        let one = i + zeros(i);
        (one - i >= 11 && bit(one) && bit(one + 1)).then_some((one, one + 2))
    };
    let mut i = 0;
    while i < bits {
        if let Some((one, next)) = eol(i)
            && let Some((_, mut end)) = eol(next)
        {
            for _ in 2..6 {
                match eol(end) {
                    Some((_, e)) => end = e,
                    None => break,
                }
            }
            return Some((one / 8, end.div_ceil(8)));
        }
        i += zeros(i) + 1;
    }
    None
}

/// A decoding filter and its parameters.
#[derive(Clone, Debug)]
pub(crate) struct Filter {
    pub(super) name: Rc<str>,
    /// `SubFileDecode`'s count and end-of-data string.
    pub(super) sub: (usize, Vec<u8>),
    /// `FlateDecode`'s and `LZWDecode`'s `Predictor`: what it undoes.
    pub(super) predictor: Option<Predictor>,
    /// `CCITTFaxDecode`'s parameters.
    pub(super) fax: Option<CcittParams>,
}

/// A `Predictor` (2: TIFF, 10–15: PNG) with its `Colors`, `BitsPerComponent` and `Columns`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Predictor {
    kind: u8,
    colors: usize,
    bpc: usize,
    columns: usize,
}

impl Predictor {
    /// The predictor of a filter's parameters, if it has one.
    pub(super) fn of(d: &DictRef) -> Res<Option<Self>> {
        let num = |k: &str, default: f64| d.borrow().get(&Key::name(k)).and_then(Obj::as_num).unwrap_or(default);
        let kind = num("Predictor", 1.0);
        if kind <= 1.0 {
            return Ok(None);
        }
        let (colors, bpc, columns) = (num("Colors", 1.0), num("BitsPerComponent", 8.0), num("Columns", 1.0));
        if !(kind == 2.0 || (10.0..=15.0).contains(&kind))
            || !(1.0..=32.0).contains(&colors)
            || ![1.0, 2.0, 4.0, 8.0, 16.0].contains(&bpc)
            || !(1.0..=1e6).contains(&columns)
        {
            return ps_err("rangecheck", "Predictor");
        }
        Ok(Some(Self { kind: kind as u8, colors: colors as usize, bpc: bpc as usize, columns: columns as usize }))
    }

    /// The data the predictor made `data` from.
    fn undo(self, data: &[u8]) -> Vec<u8> {
        // A row longer than the data is the data.
        let row = (self.colors * self.bpc * self.columns).div_ceil(8).min(data.len().max(1));
        // Bytes per pixel (at least one) is how far back the left neighbour is.
        let bpp = (self.colors * self.bpc).div_ceil(8).max(1);
        if self.kind == 2 {
            // Horizontal differencing (ISO 32000-1, §7.4.4.4): each component is stored as its
            // difference from the same component of the pixel to its left, wrapping within its bit
            // width. Each row starts again, and the padding bits at a row's end stay as they are.
            let mut out = data.to_vec();
            for line in out.chunks_mut(row.max(1)) {
                match self.bpc {
                    8 => {
                        for i in bpp..line.len() {
                            let left = line.get(i - bpp).copied().unwrap_or(0);
                            if let Some(b) = line.get_mut(i) {
                                *b = b.wrapping_add(left);
                            }
                        }
                    }
                    // 16-bit components are big-endian and add as 16-bit numbers.
                    16 => {
                        let byte = |line: &[u8], i: usize| line.get(i).copied().unwrap_or(0);
                        for i in (bpp..line.len().saturating_sub(1)).step_by(2) {
                            let left = u16::from_be_bytes([byte(line, i - bpp), byte(line, i - bpp + 1)]);
                            let sum = u16::from_be_bytes([byte(line, i), byte(line, i + 1)]).wrapping_add(left);
                            if let Some(w) = line.get_mut(i..i + 2) {
                                w.copy_from_slice(&sum.to_be_bytes());
                            }
                        }
                    }
                    // 1, 2 or 4 bits: components are packed from each byte's high bit.
                    bits @ (1 | 2 | 4) => {
                        let mask = (1u8 << bits) - 1;
                        let shift = |k: usize| 8 - bits - k * bits % 8;
                        let sample = |line: &[u8], k: usize| line.get(k * bits / 8).map_or(0, |b| (b >> shift(k)) & mask);
                        let samples = (line.len() * 8 / bits).min(self.colors * self.columns);
                        for k in self.colors..samples {
                            let sum = sample(line, k).wrapping_add(sample(line, k - self.colors)) & mask;
                            if let Some(b) = line.get_mut(k * bits / 8) {
                                *b = (*b & !(mask << shift(k))) | (sum << shift(k));
                            }
                        }
                    }
                    // `Predictor::of` accepts no other depth.
                    _ => {}
                }
            }
            return out;
        }
        // PNG: each row starts with its filter type.
        let mut out: Vec<u8> = Vec::with_capacity(data.len());
        let mut prev = vec![0u8; row];
        for chunk in data.chunks(row + 1) {
            let Some((&kind, line)) = chunk.split_first() else { break };
            let mut cur = line.to_vec();
            cur.resize(row, 0);
            for i in 0..row {
                let a = if i >= bpp { cur.get(i - bpp).copied().unwrap_or(0) } else { 0 };
                let b = prev.get(i).copied().unwrap_or(0);
                let c = if i >= bpp { prev.get(i - bpp).copied().unwrap_or(0) } else { 0 };
                let add = match kind {
                    1 => a,
                    2 => b,
                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                    4 => paeth(a, b, c),
                    _ => 0,
                };
                if let Some(v) = cur.get_mut(i) {
                    *v = v.wrapping_add(add);
                }
            }
            out.extend_from_slice(cur.get(..line.len().min(row)).unwrap_or_default());
            prev = cur;
        }
        out
    }
}

/// The PNG Paeth predictor.
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// `CCITTFaxDecode`'s parameters (PLRM 3rd ed., §3.13, `CCITTFaxDecode` parameters; ISO 32000-2,
/// §7.4.6): `K` (below 0 Group 4, 0 Group 3 one-dimensional, above 0 Group 3 mixed), `Columns`,
/// `Rows`, `EndOfBlock`, `EndOfLine`, `EncodedByteAlign` and `BlackIs1`, with their defaults where
/// `d` leaves them out. `Columns` outside 1 to 65,535 and `Rows` below 0 are a `rangecheck`.
pub(super) fn fax_settings(d: Option<&DictRef>) -> Res<CcittParams> {
    let get = |k: &str| d.and_then(|d| d.borrow().get(&Key::name(k)).cloned());
    let num = |k: &str, default: f64| get(k).and_then(|o| o.as_num()).unwrap_or(default);
    let flag = |k: &str, default: bool| match get(k) {
        Some(Obj::Bool(b)) => b,
        _ => default,
    };
    let (k, columns, rows) = (num("K", 0.0), num("Columns", 1728.0), num("Rows", 0.0));
    if !k.is_finite() || !(1.0..=65_535.0).contains(&columns) || !(0.0..=f64::from(u32::MAX)).contains(&rows) {
        return ps_err("rangecheck", "CCITTFaxDecode");
    }
    // Group 4 below 0, one-dimensional Group 3 at 0, mixed Group 3 above (the row's tag bit says
    // how it is coded, so any positive `K` reads the same); `as` saturates.
    let k = if k < 0.0 {
        -1
    } else if k == 0.0 {
        0
    } else {
        (k as i64).max(1)
    };
    Ok(CcittParams {
        k,
        columns: columns as i64,
        rows: rows as i64,
        end_of_block: flag("EndOfBlock", true),
        end_of_line: flag("EndOfLine", false),
        encoded_byte_align: flag("EncodedByteAlign", false),
        black_is_1: flag("BlackIs1", false),
    })
}

/// Whether the ASCII85 data `raw`, which has no end, is only cut short: more data can still complete
/// its last group or its `~>`.
fn ascii85_goes_on(raw: &[u8]) -> bool {
    // A `~` ends the last group, so only the `>` can follow.
    if let Some(end) = raw.iter().rposition(|b| !b.is_ascii_whitespace() && *b != 0)
        && raw.get(end) == Some(&b'~')
    {
        return craft_eps::ascii85::decode(&[raw, b">"].concat(), ps::MAX_ASCII85).is_some();
    }
    let mut data = craft_eps::ascii85::Decoder::new(raw, ps::MAX_ASCII85);
    std::io::copy(&mut data, &mut std::io::sink()).is_err_and(|e| e.kind() == std::io::ErrorKind::UnexpectedEof)
}

/// The bytes `f` decodes from `raw`, how many it read, and the channels of a decoded JPEG. `cost`
/// gets the work it did, also when it fails.
pub(super) fn decode(f: &Filter, raw: &[u8], cost: &mut Cost) -> Res<(Vec<u8>, usize, Option<u8>)> {
    let (data, used) = match &*f.name {
        "ASCIIHexDecode" => {
            let end = raw.iter().position(|b| *b == b'>');
            let body = raw.get(..end.unwrap_or(raw.len())).unwrap_or_default();
            let data = hex_decode(body);
            // A character that is no digit stays one whatever follows.
            cost.cut = end.is_none() && data.is_some();
            (data.ok_or(PsError::Ps("ioerror", "ASCIIHexDecode".into()))?, end.map_or(raw.len(), |e| e + 1))
        }
        "ASCII85Decode" => {
            let end = ps::ascii85_end(raw);
            let mut text = String::from_utf8_lossy(raw.get(..end.as_ref().map_or(raw.len(), |e| e.start)).unwrap_or_default()).into_owned();
            text.push_str("~>");
            let data = ps::ascii85_decode(&text);
            cost.cut = end.is_none() && (data.is_some() || ascii85_goes_on(raw));
            (data.ok_or(PsError::Ps("ioerror", "ASCII85Decode".into()))?, end.map_or(raw.len(), |e| e.end))
        }
        "RunLengthDecode" => run_length(raw, cost)?,
        "FlateDecode" | "LZWDecode" => {
            let (data, used) = if &*f.name == "FlateDecode" { flate(raw, cost)? } else { lzw(raw, cost)? };
            match f.predictor {
                Some(p) => (p.undo(&data), used),
                None => (data, used),
            }
        }
        "DCTDecode" => {
            let (d, used, channels) = dct(raw, cost)?;
            return Ok((d, used, Some(channels)));
        }
        "CCITTFaxDecode" => match f.fax {
            Some(settings) => fax(raw, settings, cost)?,
            None => return io("CCITTFaxDecode"),
        },
        "SubFileDecode" => {
            let (count, eod) = &f.sub;
            if eod.is_empty() {
                // A count of 0 without an end string sets no end: the data passes through whole.
                let n = if *count == 0 { raw.len() } else { (*count).min(raw.len()) };
                (raw.get(..n).unwrap_or_default().to_vec(), n)
            } else {
                let (mut at, mut seen) = (0, 0);
                loop {
                    match find(raw.get(at..).unwrap_or_default(), eod) {
                        Some(i) if seen < *count => {
                            seen += 1;
                            at += i + eod.len();
                        }
                        Some(i) => break (raw.get(..at + i).unwrap_or_default().to_vec(), at + i + eod.len()),
                        None => break (raw.to_vec(), raw.len()),
                    }
                }
            }
        }
        // Reads all of its source (up to the end of the filters below it) and keeps it.
        "NullEncode" | "ReusableStreamDecode" => (raw.to_vec(), raw.len()),
        other => return ps_err("undefined", other),
    };
    Ok((data, used, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A baseline CMYK JPEG of `width` × `height` pixels whose every block is blank: one-bit
    /// Huffman codes for a DC difference of 0 and an end of block, so its scan is all zero bytes.
    fn blank_cmyk_jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8];
        j.extend([0xFF, 0xEE, 0, 14]);
        j.extend(b"Adobe");
        j.extend([0, 100, 0, 0, 0, 0, 0]);
        j.extend([0xFF, 0xDB, 0, 67, 0]);
        j.extend([1u8; 64]);
        j.extend([0xFF, 0xC0, 0, 20, 8]);
        j.extend(height.to_be_bytes());
        j.extend(width.to_be_bytes());
        j.push(4);
        for id in 1..=4u8 {
            j.extend([id, 0x11, 0]);
        }
        for class in [0x00, 0x10] {
            j.extend([0xFF, 0xC4, 0, 20, class, 1]);
            j.extend([0u8; 15]);
            j.push(0);
        }
        j.extend([0xFF, 0xDA, 0, 14, 4]);
        for id in 1..=4u8 {
            j.extend([id, 0]);
        }
        j.extend([0, 63, 0]);
        let blocks = usize::from(width).div_ceil(8) * usize::from(height).div_ceil(8) * 4;
        j.resize(j.len() + (blocks * 2).div_ceil(8), 0);
        j.extend([0xFF, 0xD9]);
        j
    }

    /// Text without its end is read on while more of it can help. An invalid character is damage at once.
    #[test]
    fn only_ascii_data_that_can_go_on_counts_as_cut_short() {
        for (name, raw, expected, cut) in [
            ("ASCIIHexDecode", b"4142 4".as_slice(), Some(b"AB@".as_slice()), true),
            ("ASCIIHexDecode", b"4142 x", None, false),
            ("ASCIIHexDecode", b"4142>", Some(b"AB"), false),
            ("ASCII85Decode", b"5sdq,", Some(b"ABCD"), true),
            // One digit of the next group, and the first half of the end.
            ("ASCII85Decode", b"5sdq,5", None, true),
            ("ASCII85Decode", b"5sdq,~ ", None, true),
            // A `~` ends a group, and no group has one digit.
            ("ASCII85Decode", b"5sdq,5~ ", None, false),
            ("ASCII85Decode", b"5sdq,x", None, false),
            ("ASCII85Decode", b"5sdq,~>", Some(b"ABCD"), false),
        ] {
            let filter = Filter { name: name.into(), fax: None, predictor: None, sub: (0, vec![]) };
            let mut cost = Cost::default();
            let data = decode(&filter, raw, &mut cost).ok().map(|(data, ..)| data);
            assert_eq!((data.as_deref(), cost.cut), (expected, cut), "{name} of {}", raw.escape_ascii());
        }
    }

    /// Group 3 two-dimensional data without its end is read on, except after an invalid code in its
    /// first row. An invalid code in a later row leaves the end to find.
    #[test]
    fn fax_data_damaged_in_its_first_row_is_not_read_on() {
        let settings =
            CcittParams { k: 4, columns: 1, rows: 0, end_of_block: true, end_of_line: false, encoded_byte_align: false, black_is_1: false };
        // A 1 tag bit starts each row, and a white run of 1 is 000111. No run starts with nine zeros.
        for (raw, rows, cut) in [([0x80, 0, 0, 0, 0].as_slice(), None, false), (&[0x8F, 0, 0, 0, 0], Some(1), true), (&[0x80], None, true)] {
            let mut cost = Cost::default();
            let read = fax(raw, settings, &mut cost).ok().map(|(data, _)| data.len());
            assert_eq!((read, cost.cut), (rows, cut), "{raw:x?}");
        }
    }

    /// A CMYK JPEG past the DCTDecode pixel limit is refused before its inks are decoded, as an RGB
    /// one is; a small one is read as four channels.
    #[test]
    fn cmyk_jpegs_past_the_dct_limit_are_refused() {
        let (w, h) = (16_384u16, 8_193u16);
        assert!(u64::from(w) * u64::from(h) > MAX_DCT_PIXELS);
        let mut cost = Cost::default();
        assert!(matches!(dct(&blank_cmyk_jpeg(w, h), &mut cost), Err(PsError::Limit(_))));
        let (data, _, channels) = dct(&blank_cmyk_jpeg(16, 8), &mut cost).expect("a small blank CMYK JPEG");
        assert_eq!((data.len(), channels), (16 * 8 * 4, 4));
    }

    /// Without the memory for its inks a CMYK JPEG is refused, not read as three channels.
    #[test]
    fn a_cmyk_jpeg_without_the_memory_for_its_inks_is_refused() {
        let jpeg = blank_cmyk_jpeg(16, 8);
        let read = |room| vectorcraft_doc::cmyk::with_image_room(room, || dct(&jpeg, &mut Cost::default())).map(|(_, _, channels)| channels);
        assert!(matches!(read(16 * 8 * 4 - 1), Err(PsError::Limit(_))));
        assert!(matches!(read(16 * 8 * 4), Ok(4)));
    }
}
