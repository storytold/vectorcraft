//! Block definitions and INSERT entities for the DXF writer.
//!
//! Temporary: `craft_dxf::drawing` at the pinned craft-libs revision writes only the model and
//! paper space blocks. storytold/craft-libs#5381 adds `Block`, `Drawing::blocks` and
//! `Codes::insert`; once it merges and the pin moves past it, this module is removed and
//! `scene.rs` uses those instead. Until then [`write`] adds the user blocks to the file that
//! `Drawing::write` returns, with the same group codes #5381 writes.

use craft_dxf::drawing::{Codes, Drawing, Handle, fixed};

/// A block definition: entities written once, which INSERT entities place ([`insert`]). Its base
/// point is the origin.
#[derive(Clone, Debug)]
pub struct Block {
    pub name: String,
    /// The handle of its BLOCK_RECORD (from R13), which owns its entities.
    pub record: Handle,
    /// The handles of its BLOCK and ENDBLK records.
    pub begin: Handle,
    pub end: Handle,
    /// The entities' group codes, written with `record` as their owner.
    pub entities: String,
}

/// The start of an object: its type, and from R13 its handle, owner and first subclass.
fn object(c: &mut Codes, kind: &str, h: Handle, owner: Handle, subclass: &str) {
    c.raw(0, kind);
    if c.v.handles() {
        c.handle(5, h);
        c.handle(330, owner);
        c.raw(100, subclass);
    }
}

/// An INSERT entity owned by `owner` on `layer` that places block `block` at the origin, unscaled
/// and unrotated. It has no color of its own (ByLayer).
pub fn insert(c: &mut Codes, h: Handle, owner: Handle, layer: &str, block: &str) {
    object(c, "INSERT", h, owner, "AcDbEntity");
    c.str(8, layer);
    if c.v.handles() {
        c.raw(100, "AcDbBlockReference");
    }
    c.str(2, block);
    c.xyz(10, 0.0, 0.0);
}

/// The whole file of `d` with `blocks` written after the model and paper space blocks.
pub fn write(d: Drawing, blocks: &[Block]) -> String {
    let v = d.version;
    let out = d.write();
    if blocks.is_empty() {
        return out;
    }
    let mut defs = Codes::new(v);
    for b in blocks {
        object(&mut defs, "BLOCK", b.begin, b.record, "AcDbEntity");
        defs.raw(8, "0");
        if v.handles() {
            defs.raw(100, "AcDbBlockBegin");
        }
        defs.str(2, &b.name);
        defs.int(70, 0);
        defs.xyz(10, 0.0, 0.0);
        defs.str(3, &b.name);
        defs.raw(1, "");
        defs.append(&b.entities);
        object(&mut defs, "ENDBLK", b.end, b.record, "AcDbEntity");
        defs.raw(8, "0");
        if v.handles() {
            defs.raw(100, "AcDbBlockEnd");
        }
    }
    let defs = defs.into_string();
    if !v.handles() {
        // R12 has no model and paper space blocks: its BLOCKS section holds the user blocks only.
        let at = "  0\nSECTION\n  2\nENTITIES\n";
        return match out.find(at) {
            Some(i) => format!("{}  0\nSECTION\n  2\nBLOCKS\n{defs}  0\nENDSEC\n{}", &out[..i], &out[i..]),
            None => out,
        };
    }
    let mut records = Codes::new(v);
    for b in blocks {
        object(&mut records, "BLOCK_RECORD", b.record, fixed::BLOCK_RECORD_TABLE, "AcDbSymbolTableRecord");
        records.raw(100, "AcDbBlockTableRecord");
        records.str(2, &b.name);
        if v.r2000() {
            records.handle(340, Handle(0));
            records.int(70, 0);
            records.int(280, 1);
            records.int(281, 0);
        }
    }
    let records = records.into_string();
    let (Some(table), Some(blocks_at)) = (out.find("  0\nTABLE\n  2\nBLOCK_RECORD\n"), out.find("  0\nSECTION\n  2\nBLOCKS\n")) else {
        return out;
    };
    let count = " 70\n2\n";
    let (Some(c), Some(t_end), Some(b_end)) = (
        out[table..].find(count).map(|i| table + i),
        out[table..].find("  0\nENDTAB\n").map(|i| table + i),
        out[blocks_at..].find("  0\nENDSEC\n").map(|i| blocks_at + i),
    ) else {
        return out;
    };
    let mut s = String::with_capacity(out.len() + records.len() + defs.len());
    s.push_str(&out[..c]);
    s.push_str(&format!(" 70\n{}\n", 2 + blocks.len()));
    s.push_str(&out[c + count.len()..t_end]);
    s.push_str(&records);
    s.push_str(&out[t_end..b_end]);
    s.push_str(&defs);
    s.push_str(&out[b_end..]);
    s
}
