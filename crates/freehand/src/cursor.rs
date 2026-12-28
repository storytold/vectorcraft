//! Big-endian cursor over an untrusted byte slice. Every read fails at the end of the slice
//! instead of panicking. The failure sentence depends on which part of the file is being read.

use std::ops::Range;
use std::rc::Rc;

use crate::Error;

/// The last record id stored as a plain u16.
const PLAIN_IDS: u16 = 0xFF00;

/// One piece of a file stored in the drawing. Stored files can be most of a drawing, so their
/// pieces share its decompressed stream.
#[derive(Debug, Clone)]
pub(crate) struct Piece {
    stream: Rc<Vec<u8>>,
    range: Range<usize>,
}

impl Piece {
    pub(crate) fn bytes(&self) -> &[u8] {
        self.stream.get(self.range.clone()).unwrap_or(&[])
    }

    /// The bytes that this piece holds itself: none when it shares the stream it was read from.
    pub(crate) fn copied(&self) -> usize {
        if self.range == (0..self.stream.len()) { self.range.len() } else { 0 }
    }
}

impl From<Vec<u8>> for Piece {
    fn from(bytes: Vec<u8>) -> Self {
        Self { range: 0..bytes.len(), stream: Rc::new(bytes) }
    }
}

/// Which structural region the cursor is walking, so a short read names that region.
#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Header,
    Dict,
    List,
    Record,
}

pub(crate) struct Cur<'a> {
    data: &'a [u8],
    pub pos: usize,
    phase: Phase,
    /// Escaped record ids above this (1-based count) are refused. `usize::MAX` skips the check.
    max_id: usize,
    /// The owner of `data`, when its pieces can share it.
    owner: Option<&'a Rc<Vec<u8>>>,
}

impl<'a> Cur<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self::phased(data, Phase::Record)
    }

    /// A cursor over the records in `stream`, whose [`Piece`]s share it.
    pub(crate) fn shared(stream: &'a Rc<Vec<u8>>) -> Self {
        Self { owner: Some(stream), ..Self::new(stream) }
    }

    pub(crate) fn phased(data: &'a [u8], phase: Phase) -> Self {
        Self { data, pos: 0, phase, max_id: usize::MAX, owner: None }
    }

    pub(crate) fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
    }

    pub(crate) fn set_max_id(&mut self, max_id: usize) {
        self.max_id = max_id;
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// The user-facing sentence for a read that ran off the end of this region.
    pub(crate) fn fail(&self) -> Error {
        match self.need(self.remaining().saturating_add(1)) {
            Err(e) => e,
            Ok(()) => Error::new("the FreeHand file is cut off in a record"),
        }
    }

    fn need(&self, n: usize) -> Result<(), Error> {
        if self.remaining() >= n {
            return Ok(());
        }
        match self.phase {
            Phase::Header => Err("the FreeHand file is cut off in the header".into()),
            Phase::Dict => Err("the FreeHand file is cut off in the dictionary".into()),
            Phase::List => Err("the FreeHand file is cut off in the record list".into()),
            Phase::Record => Err("the FreeHand file is cut off in a record".into()),
        }
    }

    pub(crate) fn u8(&mut self) -> Result<u8, Error> {
        self.need(1)?;
        let b = *self.data.get(self.pos).ok_or_else(|| self.fail())?;
        self.pos += 1;
        Ok(b)
    }

    pub(crate) fn u16(&mut self) -> Result<u16, Error> {
        let b = self.bytes(2)?;
        let arr: [u8; 2] = b.try_into().map_err(|_| self.fail())?;
        Ok(u16::from_be_bytes(arr))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        let b = self.bytes(4)?;
        let arr: [u8; 4] = b.try_into().map_err(|_| self.fail())?;
        Ok(u32::from_be_bytes(arr))
    }

    /// Signed 16.16 fixed point, in points (or a plain ratio, for a matrix scale).
    pub(crate) fn fixed(&mut self) -> Result<f64, Error> {
        Ok(f64::from(self.u32()? as i32) / 65536.0)
    }

    /// A record id: 0 is none. An id past `0xFF00` takes four bytes: a negative number whose size
    /// is what the id has past `0xFF00`. So `0xFFFF` starts the ids up to `0x1FF00`, `0xFFFE` the
    /// next 65536, and so on.
    /// An escaped id past the record count is refused. A plain u16 is not: block slots can
    /// hold numbers that are not record ids. For the same reason a word below `0xFFFF` starts an
    /// escaped id only in a file with enough records to need it.
    pub(crate) fn id(&mut self) -> Result<u32, Error> {
        let v = self.u16()?;
        let past = u32::from(0xFFFF - v) << 16;
        if v <= PLAIN_IDS || (v != 0xFFFF && usize::try_from(u32::from(PLAIN_IDS) + past).unwrap_or(usize::MAX) >= self.max_id) {
            return Ok(u32::from(v));
        }
        let n = u32::from(self.u16()?);
        let id = u32::from(PLAIN_IDS) + past + (0x1_0000 - n);
        if self.max_id != usize::MAX && usize::try_from(id).unwrap_or(usize::MAX) > self.max_id {
            return Err("a FreeHand record id points past the end of the file".into());
        }
        Ok(id)
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<(), Error> {
        self.need(n)?;
        self.pos += n;
        Ok(())
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'a [u8], Error> {
        self.need(n)?;
        let start = self.pos;
        self.pos += n;
        self.data.get(start..self.pos).ok_or_else(|| self.fail())
    }

    /// The next `n` bytes, shared with the stream when the cursor has its owner, else copied.
    pub(crate) fn piece(&mut self, n: usize) -> Result<Piece, Error> {
        let start = self.pos;
        let bytes = self.bytes(n)?;
        Ok(match self.owner {
            Some(stream) => Piece { stream: Rc::clone(stream), range: start..self.pos },
            None => {
                let mut copy = Vec::new();
                copy.try_reserve_exact(n).map_err(|_| Error::new("the FreeHand file is larger than can be read"))?;
                copy.extend_from_slice(bytes);
                copy.into()
            }
        })
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        self.data.get(self.pos..).unwrap_or(&[])
    }

    pub(crate) fn peek_at(&self, abs: usize) -> Result<u8, Error> {
        self.data.get(abs).copied().ok_or_else(|| self.fail())
    }

    /// NUL-terminated bytes, the NUL consumed, capped so a missing NUL cannot run away. The error of a
    /// string past `cap` is not that of bytes that end too early: more of the file doesn't help.
    pub(crate) fn cstr(&mut self, cap: usize) -> Result<&'a [u8], Error> {
        let start = self.pos;
        let end = start.saturating_add(cap).min(self.data.len());
        let window = self.data.get(start..end).ok_or_else(|| self.fail())?;
        let Some(rel) = window.iter().position(|b| *b == 0) else {
            return Err(if window.len() == cap { Error::new("the FreeHand file has a name longer than can be read") } else { self.fail() });
        };
        self.pos = start + rel + 1;
        self.data.get(start..start + rel).ok_or_else(|| self.fail())
    }
}

/// `count * size` bytes, rejected when the product overflows or passes `limit`.
pub(crate) fn mul_size(count: u32, size: usize, limit: usize) -> Result<usize, Error> {
    let n = usize::try_from(count).map_err(|_| crate::entries())?;
    let bytes = n.checked_mul(size).ok_or_else(crate::entries)?;
    if bytes > limit { Err(crate::entries()) } else { Ok(bytes) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id in `bytes` and the bytes it took, in a file of `records` records.
    fn id_of(bytes: &[u8], records: usize) -> Result<(u32, usize), Error> {
        let mut c = Cur::new(bytes);
        c.max_id = records;
        Ok((c.id()?, c.pos))
    }

    #[test]
    fn record_ids_past_0xff00_take_four_bytes() {
        for (bytes, id, taken) in [
            ([0x00, 0x07, 0, 0], 7, 2),
            ([0xFF, 0x00, 0, 0], 0xFF00, 2),
            ([0xFF, 0xFF, 0xFF, 0xFF], 0xFF01, 4),
            ([0xFF, 0xFF, 0x00, 0x00], 0x1_FF00, 4),
            ([0xFF, 0xFE, 0xFF, 0xFF], 0x1_FF01, 4),
            ([0xFF, 0xFE, 0x00, 0x00], 0x2_FF00, 4),
            ([0xFF, 0xFD, 0xFF, 0xFF], 0x2_FF01, 4),
        ] {
            assert_eq!(id_of(&bytes, 0x3_0000).unwrap(), (id, taken), "{bytes:02X?}");
        }
    }

    #[test]
    fn a_word_below_0xffff_is_plain_until_the_file_has_records_for_it() {
        assert_eq!(id_of(&[0xFF, 0xFE, 0xFF, 0xFF], 0x1_FF00).unwrap(), (0xFFFE, 2));
        assert_eq!(id_of(&[0xFF, 0xFE, 0xFF, 0xFF], 0x1_FF01).unwrap(), (0x1_FF01, 4));
        assert!(id_of(&[0xFF, 0xFE, 0xFF, 0xFE], 0x1_FF01).is_err(), "an escaped id past the record count");
    }

    #[test]
    fn stored_pieces_share_the_stream() {
        let stream = Rc::new(vec![1, 2, 3, 4, 5]);
        let mut shared = Cur::shared(&stream);
        shared.skip(1).unwrap();
        let piece = shared.piece(3).unwrap();
        assert_eq!(piece.bytes(), [2, 3, 4]);
        assert!(std::ptr::eq(piece.bytes(), &stream[1..4]), "no copy");
        assert!(shared.piece(2).is_err());
        let copy = Cur::new(&stream).piece(2).unwrap();
        assert_eq!(copy.bytes(), [1, 2]);
    }
}
