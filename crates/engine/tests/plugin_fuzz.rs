//! Untrusted plug-ins never crash the app: mutated and garbage modules, and modules whose
//! `vc_manifest` custom section holds garbage, handed to `plugin.install`, and plug-ins returning
//! hostile output (random JSON in the object model's shape: huge or malformed coordinates, unknown ids, broken paints and gradients, junk of every type) as object
//! filters (`plugin.run`) or live effects (`effect.apply`), and plug-ins running bulk memory
//! instructions (`memory.fill`, `memory.copy`, `memory.init`, `data.drop`) on ranges in, at and past
//! the ends of memory and the data segment, under small and default budgets. Each run must end as
//! an error that leaves the document as it was, or as a document that then renders and exports,
//! without a panic, also when the plug-in is a tool and the output answers the events of a gesture.
//! A bulk memory run traps exactly when a range leaves its region.
//!
//! `PROPTEST_CASES=2000 cargo test -p vectorcraft-engine --test plugin_fuzz` runs a deeper search.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use proptest::prelude::*;
use serde_json::{Map, Value, json};
use vectorcraft_engine::{EngineError, Session, ViewInfo};
use vectorcraft_plugins::wat as tpl;
use vectorcraft_plugins::{BYTES_COPIED_PER_FUEL, Error, FUEL_SLICE, Kind, Limits, Plugin};
use vectorcraft_testkit::catch_quiet;
use vectorcraft_testkit::fixtures::rich_session;
use vectorcraft_tools::plugin_tool::editable_paths;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

const DESATURATE: &[u8] = include_bytes!("../../plugins/tests/fixtures/desaturate.wasm");

/// 64 cases each, unless `PROPTEST_CASES` asks for more.
fn config() -> ProptestConfig {
    let mut c = ProptestConfig { failure_persistence: None, ..ProptestConfig::default() };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        c.cases = 64;
    }
    c
}

/// Installs `wasm`, in place of any module installed with its id before (`replace: true`).
fn install(s: &mut Session, wasm: &[u8]) -> Result<Value, String> {
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(wasm), "replace": true})).map_err(|e| e.to_string())
}

/// The document renders and exports without panicking.
fn renders(s: &Session, what: &str) -> Result<(), TestCaseError> {
    let d = &s.doc().unwrap().doc;
    let r = catch_quiet(|| {
        let mut r = vectorcraft_render::Renderer::new();
        if let Some(ab) = d.artboards.first() {
            let _ = r.render_region(d, ab.rect, 0.25, true).to_png();
        }
        let _ = vectorcraft_svg::export(d, &vectorcraft_svg::ExportOptions::default());
        let _ = vectorcraft_engine::export_pdf(d, &vectorcraft_pdf::PdfOptions::default());
        let _ = vectorcraft_format::save_file(d);
    });
    r.map_err(|msg| TestCaseError::fail(format!("{what}: panicked: {msg}")))
}

/// Junk of every JSON type.
fn arb_junk() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (-1e3f64..1e3).prop_map(Value::from),
        "[a-zA-Z#]{0,6}".prop_map(Value::from),
    ];
    leaf.prop_recursive(2, 12, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3).prop_map(Value::Array),
            prop::collection::btree_map("[a-z]{1,5}", inner, 0..3).prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// One entry of a manifest's `extensions`: valid, dotted, mixed-case, empty or too long, or junk.
fn arb_extension() -> impl Strategy<Value = Value> {
    prop_oneof![
        4 => "[a-z0-9]{1,16}".prop_map(Value::from),
        1 => prop::sample::select(vec![".fz", "FZ", "fZ", "a b", "", "x.y", "é", "a\u{202E}", "abcdefghijklmnopq"]).prop_map(Value::from),
        1 => "[a-z0-9]{17,32}".prop_map(Value::from),
        1 => arb_junk(),
    ]
}

/// A manifest's `extensions`: `None` leaves the key out; otherwise an empty list, up to the eight
/// allowed, too many, one repeated, or junk.
fn arb_extensions() -> impl Strategy<Value = Option<Value>> {
    prop_oneof![
        1 => Just(None),
        1 => Just(Some(json!([]))),
        4 => prop::collection::vec(arb_extension(), 1..=8).prop_map(|l| Some(Value::Array(l))),
        1 => prop::collection::vec(arb_extension(), 9..=12).prop_map(|l| Some(Value::Array(l))),
        1 => "[a-z0-9]{1,8}".prop_map(|e| Some(json!([e, "fz", e]))),
        1 => arb_junk().prop_map(Some),
    ]
}

/// Numbers that tend to break arithmetic.
fn arb_num() -> impl Strategy<Value = Value> {
    prop_oneof![
        6 => (-600.0f64..600.0).prop_map(Value::from),
        1 => Just(json!(0)),
        1 => Just(json!(-0.0)),
        1 => Just(json!(1e308)),
        1 => Just(json!(-1e308)),
        1 => Just(json!(4.0e6)),
        1 => Just(json!(4.000001e6)),
        1 => Just(json!(1e-308)),
        1 => Just(json!(u64::MAX)),
        1 => Just(json!(i64::MIN)),
        1 => arb_junk(),
    ]
}

fn arb_point() -> impl Strategy<Value = Value> {
    prop_oneof![
        8 => (arb_num(), arb_num()).prop_map(|(x, y)| json!([x, y])),
        1 => (arb_num(), arb_num()).prop_map(|(x, y)| json!({"x": x, "y": y})),
        1 => arb_junk(),
    ]
}

fn arb_path() -> impl Strategy<Value = Value> {
    let anchor = (
        arb_point(),
        prop::option::of(arb_point()),
        prop::option::of(arb_point()),
        prop::option::of(prop_oneof![Just("Smooth"), Just("Corner"), Just("Weird")]),
    )
        .prop_map(|(p, i, o, k)| {
            let mut a = json!({"p": p});
            if let Some(i) = i {
                a["in"] = i;
            }
            if let Some(o) = o {
                a["out"] = o;
            }
            if let Some(k) = k {
                a["kind"] = json!(k);
            }
            a
        });
    let sub = (prop::collection::vec(anchor, 0..6), any::<bool>()).prop_map(|(anchors, closed)| json!({"anchors": anchors, "closed": closed}));
    prop_oneof![9 => prop::collection::vec(sub, 0..3).prop_map(|s| json!({"subpaths": s})), 1 => arb_junk()]
}

fn arb_color() -> impl Strategy<Value = Value> {
    prop_oneof![
        (arb_num(), arb_num(), arb_num()).prop_map(|(r, g, b)| json!({"model": "rgb", "r": r, "g": g, "b": b})),
        (arb_num(), arb_num(), arb_num(), arb_num()).prop_map(|(c, m, y, k)| json!({"model": "cmyk", "c": c, "m": m, "y": y, "k": k})),
        arb_num().prop_map(|k| json!({"model": "gray", "k": k})),
        (arb_num(), arb_num(), arb_num()).prop_map(|(l, a, b)| json!({"model": "lab", "l": l, "a": a, "b": b})),
        arb_junk(),
    ]
}

fn arb_paint() -> impl Strategy<Value = Value> {
    let stop = (arb_num(), arb_color(), arb_num(), arb_num()).prop_map(|(o, c, a, m)| json!({"offset": o, "color": c, "opacity": a, "midpoint": m}));
    let freeform = (
        prop::collection::vec((arb_point(), arb_color(), arb_num()).prop_map(|(at, c, s)| json!({"at": at, "color": c, "spread": s})), 0..3),
        arb_junk(),
    )
        .prop_map(|(points, lines)| json!({"points": points, "lines": if lines.is_array() { lines } else { json!([[0, 1, 9]]) }}));
    let gradient = (
        prop_oneof![Just("Linear"), Just("Radial"), Just("Freeform"), Just("Conic")],
        prop::collection::vec(stop, 0..4),
        prop::option::of((arb_point(), arb_point(), arb_num(), prop::option::of(arb_point()))),
        arb_num(),
        prop::option::of(freeform),
    )
        .prop_map(|(kind, stops, geom, angle, ff)| {
            let mut g = json!({"type": "gradient", "gradient": {"kind": kind, "stops": stops}, "angle": angle});
            if let Some((start, end, aspect, focal)) = geom {
                g["geom"] = json!({"start": start, "end": end, "aspect": aspect, "focal": focal});
            }
            if let Some(ff) = ff {
                g["freeform"] = ff;
            }
            g
        });
    prop_oneof![
        2 => Just(Value::Null),
        3 => (arb_color(), prop::option::of(prop_oneof![Just("White"), Just("Nope")]), arb_num())
            .prop_map(|(c, sw, t)| json!({"type": "solid", "color": c, "swatch": sw, "tint": t})),
        3 => gradient,
        1 => (prop_oneof![Just("Nope"), Just("")], prop::collection::vec(arb_num(), 6)).prop_map(|(p, xf)| json!({"type": "pattern", "pattern": p, "xf": xf})),
        1 => Just(json!({"type": "none"})),
        1 => arb_junk(),
    ]
}

/// Bytes in the passive data segment that bulk memory cases initialize memory from.
const SEGMENT_LEN: u32 = 4096;

/// Where a bulk memory plug-in keeps its output (the manifest sits at 16).
const BULK_OUTPUT_AT: u32 = 0x8000;

/// The output a bulk memory plug-in returns.
const BULK_OUTPUT: &str = r#"{"objects":[]}"#;

/// The input and parameters a bulk memory plug-in is run on directly: each takes one page, so the
/// memory then ends two pages after the module's initial pages.
const BULK_INPUT: &[u8] = BULK_OUTPUT.as_bytes();
const BULK_PARAMS: &[u8] = b"{}";

/// The end of memory in WAT, read when the instruction runs.
const MEMORY_END: &str = "(i32.shl (memory.size) (i32.const 16))";

/// A bulk memory instruction a generated plug-in runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BulkOp {
    /// `memory.fill` over the destination range.
    Fill,
    /// `memory.copy` from the source range to the destination range, which may overlap.
    Copy,
    /// `memory.init` from the data segment, then `data.drop`.
    Init,
    /// `data.drop`, then `memory.init` from the emptied segment.
    Drop,
}

impl BulkOp {
    const ALL: [BulkOp; 4] = [BulkOp::Fill, BulkOp::Copy, BulkOp::Init, BulkOp::Drop];

    /// The instruction a module running this operation contains.
    fn opcode(self) -> &'static str {
        match self {
            BulkOp::Fill => "memory.fill",
            BulkOp::Copy => "memory.copy",
            BulkOp::Init => "memory.init",
            BulkOp::Drop => "data.drop",
        }
    }
}

/// What an offset is measured from: the start, the end, or the end less the length (a range that
/// ends exactly at the end).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    Start,
    End,
    EndLessLen,
}

/// An offset into memory or the data segment: `base` plus `delta`, in the wrapping 32-bit
/// arithmetic the module computes it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Offset {
    base: Base,
    delta: i32,
}

impl Offset {
    const fn start(delta: i32) -> Self {
        Offset { base: Base::Start, delta }
    }

    /// The offset in a region that ends at `end`, for a range of `len` bytes.
    fn value(self, end: u32, len: u32) -> u32 {
        let base = match self.base {
            Base::Start => 0,
            Base::End => end,
            Base::EndLessLen => end.wrapping_sub(len),
        };
        base.wrapping_add_signed(self.delta)
    }

    /// The WAT computing the offset, with `end` the WAT of the region's end.
    fn wat(self, end: &str, len: u32) -> String {
        let base = match self.base {
            Base::Start => "(i32.const 0)".to_string(),
            Base::End => end.to_string(),
            Base::EndLessLen => format!("(i32.sub {end} (i32.const {len}))"),
        };
        format!("(i32.add {base} (i32.const {}))", self.delta)
    }
}

/// A plug-in whose run executes one bulk memory instruction.
#[derive(Clone, Copy, Debug)]
struct BulkCase {
    op: BulkOp,
    /// The destination in memory.
    dst: Offset,
    /// The source: in memory for `Copy`, in the data segment for `Init` and `Drop`.
    src: Offset,
    len: u32,
    /// The byte `Fill` writes.
    value: u8,
    /// How many times `Fill` and `Copy` run; `Init` and `Drop` run once.
    repeat: u32,
    /// Initial memory pages.
    pages: u32,
}

impl BulkCase {
    fn runs(self) -> u32 {
        match self.op {
            BulkOp::Fill | BulkOp::Copy => self.repeat.max(1),
            BulkOp::Init | BulkOp::Drop => 1,
        }
    }

    /// The memory end when the plug-in is run on [`BULK_INPUT`] and [`BULK_PARAMS`].
    fn end(self) -> u32 {
        (self.pages + 2) << 16
    }

    /// Whether every range the instruction touches lies inside memory ending at `end` and inside
    /// the data segment (empty once dropped). A range may end exactly at the end; an offset past
    /// the end traps even for zero bytes.
    fn in_bounds(self, end: u32) -> bool {
        let fits = |off: u32, end: u32| u64::from(off) + u64::from(self.len) <= u64::from(end);
        let dst = fits(self.dst.value(end, self.len), end);
        let segment = self.src.value(SEGMENT_LEN, self.len);
        match self.op {
            BulkOp::Fill => dst,
            BulkOp::Copy => dst && fits(self.src.value(end, self.len), end),
            BulkOp::Init => dst && fits(segment, SEGMENT_LEN),
            BulkOp::Drop => dst && fits(segment, 0),
        }
    }

    /// A generous estimate of the fuel the instructions use: a unit per [`BYTES_COPIED_PER_FUEL`]
    /// bytes moved, and a few per pass.
    fn fuel(self) -> u64 {
        u64::from(self.runs()) * (u64::from(self.len) / u64::from(BYTES_COPIED_PER_FUEL) + 16)
    }

    /// The plug-in module in WAT, with `manifest`.
    fn wat(self, manifest: &str) -> String {
        let (dst, len) = (self.dst.wat(MEMORY_END, self.len), self.len);
        let segment = self.src.wat(&format!("(i32.const {SEGMENT_LEN})"), len);
        let op = match self.op {
            BulkOp::Fill => format!("(memory.fill {dst} (i32.const {}) (i32.const {len}))", self.value),
            BulkOp::Copy => format!("(memory.copy {dst} {} (i32.const {len}))", self.src.wat(MEMORY_END, len)),
            BulkOp::Init => format!("(memory.init $seg {dst} {segment} (i32.const {len})) (data.drop $seg)"),
            BulkOp::Drop => format!("(data.drop $seg) (memory.init $seg {dst} {segment} (i32.const {len}))"),
        };
        let run = format!(
            "(local $n i32) (local.set $n (i32.const {runs}))
    (block $done (loop $again
      (br_if $done (i32.eqz (local.get $n)))
      (local.set $n (i32.sub (local.get $n) (i32.const 1)))
      {op}
      (br $again)))
    (i64.or (i64.shl (i64.const {out_len}) (i64.const 32)) (i64.const {BULK_OUTPUT_AT}))",
            runs = self.runs(),
            out_len = BULK_OUTPUT.len(),
        );
        let bytes: String = (0..SEGMENT_LEN).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let extra = format!(r#"(data $seg "{}") (data (i32.const {BULK_OUTPUT_AT}) "{}")"#, bytes, tpl::string(BULK_OUTPUT));
        tpl::module(manifest, &run, &extra, self.pages)
    }
}

/// Lengths: zero, a byte, around the bytes a unit of fuel pays for, the data segment's length, a
/// page, a mebibyte, or anything up to four pages.
fn arb_bulk_len() -> impl Strategy<Value = u32> {
    let per = BYTES_COPIED_PER_FUEL;
    prop_oneof![
        3 => prop::sample::select(vec![0u32, 1, per - 1, per, per + 1, SEGMENT_LEN - 1, SEGMENT_LEN, SEGMENT_LEN + 1, 0xffff, 0x1_0000, 0x1_0001, 1 << 20]),
        1 => 0u32..0x4_0000,
    ]
}

/// Offsets: near the start, ending at, before or past the end, at the end, or one past it.
fn arb_bulk_offset() -> impl Strategy<Value = Offset> {
    prop_oneof![
        3 => prop::sample::select(vec![0i32, 1, 100, BULK_OUTPUT_AT as i32]).prop_map(Offset::start),
        3 => (-2i32..=2).prop_map(|delta| Offset { base: Base::EndLessLen, delta }),
        2 => (-1i32..=1).prop_map(|delta| Offset { base: Base::End, delta }),
        1 => any::<i32>().prop_map(Offset::start),
    ]
}

/// How many times `Fill` and `Copy` run.
#[derive(Clone, Copy, Debug)]
enum Repeat {
    Times(u32),
    /// As many passes as a slice of fuel pays for the bytes, plus this (at most 2,000 passes).
    AroundSlice(i64),
}

/// Bulk memory cases in initial memories of 1, 2 or 17 pages.
fn arb_bulk_case() -> impl Strategy<Value = BulkCase> {
    (
        prop::sample::select(BulkOp::ALL.to_vec()),
        arb_bulk_offset(),
        arb_bulk_offset(),
        arb_bulk_len(),
        any::<u8>(),
        prop_oneof![8 => Just(Repeat::Times(1)), 2 => (2u32..=4).prop_map(Repeat::Times), 1 => (-1i64..=1).prop_map(Repeat::AroundSlice)],
        prop::sample::select(vec![1u32, 2, 17]),
    )
        .prop_map(|(op, dst, src, len, value, repeat, pages)| {
            let repeat = match repeat {
                Repeat::Times(n) => n,
                Repeat::AroundSlice(k) => {
                    let slice = (FUEL_SLICE * u64::from(BYTES_COPIED_PER_FUEL) / u64::from(len.max(1))) as i64;
                    (slice + k).clamp(1, 2_000) as u32
                }
            };
            BulkCase { op, dst, src, len, value, repeat, pages }
        })
}

/// The fuel a direct run gets: the default budget, or a budget of its own for each call with none
/// added per input byte: a small fixed one, or [`BulkCase::fuel`] plus or minus a little.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fuel {
    Default,
    Fixed(u64),
    AroundCost(i64),
}

fn arb_fuel() -> impl Strategy<Value = Fuel> {
    prop_oneof![
        4 => Just(Fuel::Default),
        1 => prop::sample::select(vec![1u64, 100, 1_000, 10_000]).prop_map(Fuel::Fixed),
        2 => (-64i64..64).prop_map(Fuel::AroundCost),
    ]
}

/// Runs `case` directly under `fuel`, without the engine.
fn run_bulk(case: BulkCase, fuel: Fuel) -> Result<Vec<u8>, Error> {
    let wasm = wat::parse_str(case.wat(&tpl::manifest("fuzz.bulk", "filter", "{}"))).unwrap();
    let plugin = Plugin::load(&wasm, Limits::default()).unwrap();
    let fuel_base = match fuel {
        Fuel::Default => return plugin.run(BULK_INPUT, BULK_PARAMS),
        Fuel::Fixed(f) => f,
        Fuel::AroundCost(k) => case.fuel().saturating_add_signed(k).max(1),
    };
    plugin.run_limited(BULK_INPUT, BULK_PARAMS, &Limits { fuel_base, fuel_per_byte: 0, ..Limits::default() })
}

#[test]
fn bulk_memory_cases_reach_their_instruction() {
    for op in BulkOp::ALL {
        let base = BulkCase { op, dst: Offset::start(0x1_0000), src: Offset::start(0), len: 1, value: 7, repeat: 1, pages: 2 };
        let (inside, outside) = match op {
            BulkOp::Fill | BulkOp::Copy => (base, BulkCase { dst: Offset { base: Base::End, delta: 0 }, ..base }),
            BulkOp::Init => (base, BulkCase { src: Offset { base: Base::End, delta: 0 }, ..base }),
            BulkOp::Drop => (BulkCase { len: 0, ..base }, base),
        };
        let src = inside.wat(&tpl::manifest("fuzz.bulk", "filter", "{}"));
        assert!(src.contains(op.opcode()), "{op:?} emits no {}", op.opcode());
        wat::parse_str(&src).unwrap();
        assert!(inside.in_bounds(inside.end()) && !outside.in_bounds(outside.end()), "{op:?}");
        assert!(run_bulk(inside, Fuel::Default).is_ok(), "{op:?} failed in bounds");
        let r = run_bulk(outside, Fuel::Default);
        assert!(matches!(r, Err(Error::Trap(_))), "{op:?} out of bounds gave {r:?}");
    }
}

/// An output object: an input object's id (by index into the inputs) or a random one, and any of
/// the object keys.
fn arb_object() -> impl Strategy<Value = (Option<usize>, Value)> {
    let stroke = (arb_paint(), prop::option::of(arb_num())).prop_map(|(p, w)| json!({"paint": p, "width": w}));
    (
        prop::option::of(0usize..8),
        prop::option::of(prop_oneof![Just(json!("path")), Just(json!("compound")), arb_junk()]),
        prop::option::of(arb_path()),
        prop::option::of(prop_oneof![Just(json!("evenodd")), Just(json!("nonzero")), arb_junk()]),
        prop::option::of(prop::collection::vec(arb_paint(), 0..3)),
        prop::option::of(prop::collection::vec(stroke, 0..3)),
        prop::option::of(arb_num()),
        prop::option::of(prop_oneof![Just(json!("name")), arb_junk()]),
    )
        .prop_map(|(id, t, path, rule, fills, strokes, opacity, name)| {
            let mut o = Map::new();
            for (k, v) in [
                ("type", t),
                ("path", path),
                ("fillRule", rule),
                ("fills", fills.map(Value::from)),
                ("strokes", strokes.map(Value::from)),
                ("opacity", opacity),
                ("name", name),
            ] {
                if let Some(v) = v {
                    o.insert(k.into(), v);
                }
            }
            (id, Value::Object(o))
        })
}

/// The keys a piece or a fill or stroke of an effect that declares `appearanceOutput` may carry:
/// opacity, a blending mode (known, wrongly spelled or junk) and effect records (built-in ones
/// with random parameters, plug-in effects including the effect itself, junk), up to past the cap.
fn arb_look() -> impl Strategy<Value = Map<String, Value>> {
    let id = prop_oneof![
        Just(json!("path.offsetPath")),
        Just(json!("stylize.dropShadow")),
        Just(json!("distort.twist")),
        Just(json!("blur.gaussianBlur")),
        Just(json!("threeD.extrude")),
        Just(json!("plugin.fuzz.looks")),
        arb_junk(),
    ];
    let params = prop_oneof![Just(Value::Null), arb_num().prop_map(|n| json!({"offset": n, "angle": n, "radius": n, "opacity": n})), arb_junk()];
    let record = (id, params, prop::option::of(prop_oneof![any::<bool>().prop_map(Value::from), arb_junk()])).prop_map(|(id, params, visible)| {
        let mut r = Map::new();
        r.insert("id".into(), id);
        if !params.is_null() {
            r.insert("params".into(), params);
        }
        if let Some(v) = visible {
            r.insert("visible".into(), v);
        }
        Value::Object(r)
    });
    let blend = prop_oneof![Just(json!("Multiply")), Just(json!("Screen")), Just(json!("multiply")), arb_junk()];
    let effects = prop_oneof![prop::collection::vec(record, 0..20).prop_map(Value::from), arb_junk()];
    (prop::option::of(arb_num()), prop::option::of(blend), prop::option::of(effects)).prop_map(|(opacity, blend, effects)| {
        let mut m = Map::new();
        for (k, v) in [("opacity", opacity), ("blend", blend), ("effects", effects)] {
            if let Some(v) = v {
                m.insert(k.into(), v);
            }
        }
        m
    })
}

/// The output document: objects (ids resolved against `inputs`; out-of-range indices become
/// unknown ids), or junk.
fn output(objects: &[(Option<usize>, Value)], inputs: &[u64], junk: Option<Value>) -> String {
    if let Some(j) = junk {
        return j.to_string();
    }
    let list: Vec<Value> = objects
        .iter()
        .map(|(id, o)| {
            let mut o = o.clone();
            if let Some(i) = id {
                o["id"] = json!(inputs.get(*i).copied().unwrap_or(9_999_999 + *i as u64));
            }
            o
        })
        .collect();
    json!({ "objects": list }).to_string()
}

/// The commands the fuzzed panel's `commandAllowlist` names: the first of [`PANEL_COMMANDS`].
const PANEL_ALLOWLIST: &str = r#"["shape.rectangle","shape.ellipse","object.group","object.ungroup","object.move",
"object.arrange.bringToFront","select.all","select.none","path.join","paint.setFill","stroke.set","text.create","text.setText",
"variable.define","variable.bind"]"#;

/// Command ids a panel may return: ones its allowlist names, ones it doesn't, and ones that don't
/// exist.
const PANEL_COMMANDS: &[&str] = &[
    "shape.rectangle",
    "shape.ellipse",
    "object.group",
    "object.ungroup",
    "object.move",
    "object.arrange.bringToFront",
    "select.all",
    "select.none",
    "path.join",
    "paint.setFill",
    "stroke.set",
    "text.create",
    "text.setText",
    "variable.define",
    "variable.bind",
    "dataset.import",
    "dataset.export",
    "dataset.next",
    "text.addFontFiles",
    "text.useDocumentFonts",
    "file.save",
    "plugin.remove",
    "command.batch",
    "nope.nothing",
];

/// A panel's output: its panel, state and commands with junk parameters, or junk.
fn arb_panel_output() -> impl Strategy<Value = String> {
    let command = (prop::sample::select(PANEL_COMMANDS), prop::option::of(arb_junk()))
        .prop_map(|(c, p)| if let Some(p) = p { json!({"command": c, "params": p}) } else { json!({"command": c}) });
    let answer =
        (arb_junk(), prop::option::of(arb_junk()), prop::option::of(prop::collection::vec(command, 0..6))).prop_map(|(panel, state, commands)| {
            let mut o = json!({"panel": if panel.is_object() { panel } else { json!({"items": [panel]}) }});
            if let Some(st) = state {
                o["state"] = st;
            }
            if let Some(c) = commands {
                o["commands"] = Value::Array(c);
            }
            o.to_string()
        });
    prop_oneof![4 => answer, 1 => arb_junk().prop_map(|j| j.to_string())]
}

/// A tool's answer: its objects, each with the index of the input it changes, and its other keys.
type ToolAnswer = (Vec<(Option<usize>, Value)>, Map<String, Value>);

/// A tool's answer to one event: objects (ids resolved against `inputs` by [`output`]) with guides,
/// state, a transform of the selection and other keys that are valid, hostile or junk.
fn arb_tool_answer() -> impl Strategy<Value = ToolAnswer> {
    let guide =
        (prop::collection::vec(arb_point(), 0..5), any::<bool>(), arb_junk()).prop_map(|(p, c, d)| json!({"points": p, "closed": c, "dashed": d}));
    let guides = prop_oneof![3 => prop::collection::vec(guide, 0..4).prop_map(Value::from), 1 => arb_junk()];
    let matrix = prop_oneof![4 => prop::collection::vec(-3.0f64..3.0, 6).prop_map(Value::from), 1 => arb_junk()];
    let transform = (matrix, any::<bool>()).prop_map(|(matrix, copy)| json!({"matrix": matrix, "copy": copy}));
    let more =
        (prop::option::of(guides), prop::option::of(arb_junk()), prop::option::weighted(0.1, arb_junk()), prop::option::weighted(0.3, transform))
            .prop_map(|(guides, state, error, transform)| {
                let keys = [("guides", guides), ("state", state), ("error", error), ("transform", transform)];
                keys.into_iter().filter_map(|(k, v)| Some((k.to_string(), v?))).collect()
            });
    (prop::collection::vec(arb_object(), 0..4), more)
}

/// One pointer event or key press of a gesture.
#[derive(Clone, Copy, Debug)]
enum Input {
    Pointer(PointerKind, f64, f64, Mods),
    Key(ToolKey),
}

fn arb_input() -> impl Strategy<Value = Input> {
    let kind = prop::sample::select(vec![
        PointerKind::Down,
        PointerKind::Drag,
        PointerKind::Drag,
        PointerKind::Up,
        PointerKind::Move,
        PointerKind::DoubleClick,
        PointerKind::TripleClick,
    ]);
    let at = || prop_oneof![8 => -50.0f64..650.0, 1 => Just(1e308), 1 => Just(-4.0e6)];
    let mods = (any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(shift, alt, cmd)| Mods { shift, alt, cmd, ..Mods::default() });
    let key = prop::sample::select(vec![ToolKey::Escape, ToolKey::Enter, ToolKey::Right, ToolKey::Left, ToolKey::Up, ToolKey::Down]);
    prop_oneof![5 => (kind, at(), at(), mods).prop_map(|(k, x, y, m)| Input::Pointer(k, x, y, m)), 1 => key.prop_map(Input::Key)]
}

/// Sends `inputs` to the tool of plug-in `id`, then chooses Selection and returns the number of undo steps made.
/// With `hover` enabled, the drag and release texts also answer `hover` and `hoverEnd`, and the pointer leaves the canvas.
fn tool_gesture(mut s: Session, id: &str, texts: &[String], inputs: &[Input], hover: bool) -> Result<usize, TestCaseError> {
    s.allow_plugin_grants_from_requests();
    let (api, permissions) =
        if hover { (10, json!(["doc.read", "doc.write", "ui.tool", "ui.hover"])) } else { (8, json!(["doc.read", "doc.write", "ui.tool"])) };
    let manifest = json!({
        "id": id, "name": "Fuzz", "version": "1", "abi": 1, "api": api, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
    });
    let mut events: Vec<(&str, &str)> = ["down", "drag", "up", "key", "doubleClick"].into_iter().zip(texts.iter().map(String::as_str)).collect();
    if hover {
        // A tool of this API level may also transform what is selected.
        s.execute("select.all", &json!({})).unwrap();
        events.extend([("hover", texts[1].as_str()), ("hoverEnd", texts[2].as_str())]);
    }
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::tool(&manifest.to_string(), &events)).unwrap());
    s.execute("plugin.install", &json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
    let view = ViewInfo::default();
    s.select_tool(&format!("plugin.{id}"), view).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let r = catch_quiet(|| {
        for input in inputs {
            let done = match *input {
                Input::Pointer(kind, x, y, mods) => s.pointer(&PointerEvent { mods, ..PointerEvent::new(kind, x, y) }, view),
                Input::Key(key) => s.tool_key(key, Mods::default(), view),
            };
            if let Err(e @ EngineError::Internal { .. }) = done {
                return Err(e);
            }
        }
        if hover {
            s.tool_hover_ended(view);
        }
        s.select_tool("selection", view)
    });
    match r {
        Err(msg) => return Err(TestCaseError::fail(format!("panicked on {texts:?}: {msg}"))),
        Ok(Err(e)) => return Err(TestCaseError::fail(format!("the host failed on {texts:?}: {e}"))),
        Ok(Ok(())) => {}
    }
    let made = s.doc().unwrap().history.undo.len() - steps;
    if made == 0 {
        prop_assert!(s.doc().unwrap().doc.layers == before.layers, "a gesture that kept nothing changed the document: {:?}", texts);
    }
    renders(&s, "a tool's output")?;
    for _ in 0..made {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    prop_assert!(s.doc().unwrap().doc.layers == before.layers, "undo takes the gestures back: {:?}", texts);
    Ok(made)
}

/// A Cmd-drag of the Selection tool that a plug-in's tool lent, whose release never comes: a move
/// with no button held and then another tool take the drag back; a second press and its release
/// keep it as one undo step.
#[test]
fn a_lent_selection_drag_without_its_release_is_taken_back_or_one_step() {
    let texts = vec![json!({"objects": []}).to_string(); 5];
    let (cmd, plain) = (Mods { cmd: true, ..Mods::default() }, Mods::default());
    let moved_on = [
        Input::Pointer(PointerKind::Down, 184.74465216087782, 156.7170549428026, cmd),
        Input::Pointer(PointerKind::Drag, 0.0, 0.0, plain),
        Input::Pointer(PointerKind::Move, 0.0, 0.0, plain),
    ];
    assert_eq!(tool_gesture(rich_session(), "fuzz.lent", &texts, &moved_on, false).unwrap(), 0);
    let pressed_again = [
        Input::Pointer(PointerKind::Down, 351.9753386341207, 243.0471066402857, cmd),
        Input::Pointer(PointerKind::Drag, 15.37913580826255, 0.0, plain),
        Input::Pointer(PointerKind::Down, 0.0, 0.0, plain),
        Input::Pointer(PointerKind::Up, 0.0, 0.0, plain),
    ];
    assert_eq!(tool_gesture(rich_session(), "fuzz.lent", &texts, &pressed_again, false).unwrap(), 1);
}

proptest! {
    #![proptest_config(config())]

    /// Whatever a plug-in's tool returns for whatever gesture, the gesture ends as undo steps of its
    /// own or as nothing.
    #[test]
    fn hostile_tool_output_never_crashes(
        answers in prop::collection::vec(arb_tool_answer(), 5),
        junk in prop::option::weighted(0.1, arb_junk()),
        inputs in prop::collection::vec(arb_input(), 1..8),
    ) {
        for (id, hover) in [("fuzz.tool", false), ("fuzz.tool.hover", true)] {
            let s = rich_session();
            let paths: Vec<u64> = editable_paths(&s.doc().unwrap().doc, None).into_iter().map(|id| id.0).collect();
            let texts: Vec<String> = answers.iter().map(|(objects, more)| {
                let mut out: Value = serde_json::from_str(&output(objects, &paths, junk.clone())).unwrap();
                if let Some(o) = out.as_object_mut() {
                    o.extend(more.clone());
                }
                out.to_string()
            }).collect();
            tool_gesture(s, id, &texts, &inputs, hover)?;
        }
    }

    #[test]
    fn hostile_panel_output_never_crashes(out in arb_panel_output(), values in arb_junk()) {
        let mut s = rich_session();
        s.allow_plugin_grants_from_requests();
        s.execute("select.all", &json!({})).unwrap();
        let src = tpl::returning(&tpl::panel("fuzz.panel", PANEL_ALLOWLIST, "[]"), &out);
        let grant: Value = serde_json::from_str(tpl::PANEL_PERMISSIONS).unwrap();
        let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
        s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let r = catch_quiet(|| {
            s.execute("plugin.panelEvent", &json!({"id": "fuzz.panel", "event": {"type": "click", "target": "go"}, "values": values}))
                .map(|_| ())
        });
        match r {
            Err(msg) => return Err(TestCaseError::fail(format!("panicked on {out}: {msg}"))),
            // The session catches a host panic and reports it as `Internal`, with the document
            // restored: that is a crash too.
            Ok(Err(e @ EngineError::Internal { .. })) => return Err(TestCaseError::fail(format!("the host panicked on {out}: {e}"))),
            Ok(Err(_)) => prop_assert!(s.doc().unwrap().doc == before, "a failed event changed the document: {}", out),
            Ok(Ok(())) => {}
        }
        renders(&s, &out)?;
    }

    #[test]
    fn hostile_filter_and_effect_output_never_crashes(
        objects in prop::collection::vec(arb_object(), 0..5),
        junk in prop::option::weighted(0.1, arb_junk()),
        effect in any::<bool>(),
    ) {
        let mut s = rich_session();
        s.execute("select.all", &json!({})).unwrap();
        let st = s.doc().unwrap();
        let inputs: Vec<u64> = vectorcraft_plugins::objects::filter_targets(&st.doc, &st.selection.objects).iter().map(|i| i.0).collect();
        let out = output(&objects, &inputs, junk);
        let id = if effect { "fuzz.effect" } else { "fuzz.filter" };
        let src = tpl::returning(&tpl::manifest(id, if effect { "effect" } else { "filter" }, "{}"), &out);
        install(&mut s, &wat::parse_str(src).unwrap()).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let r = catch_quiet(|| {
            if effect {
                s.execute("effect.apply", &json!({"effect": format!("plugin.{id}")})).map(|_| ())
            } else {
                s.execute("plugin.run", &json!({"id": id})).map(|_| ())
            }
        });
        match r {
            Err(msg) => return Err(TestCaseError::fail(format!("panicked on {out}: {msg}"))),
            Ok(Err(e @ EngineError::Internal { .. })) => return Err(TestCaseError::fail(format!("the host panicked on {out}: {e}"))),
            Ok(Err(_)) => prop_assert!(s.doc().unwrap().doc == before, "a failed run changed the document: {}", out),
            Ok(Ok(())) => {}
        }
        renders(&s, &out)?;
    }

    /// A live effect that declares `paintOutput` returning hostile pieces, on objects or on a fill:
    /// drawing, export and Expand Appearance never crash.
    #[test]
    fn hostile_painted_effect_output_never_crashes(
        objects in prop::collection::vec(arb_object(), 0..5),
        junk in prop::option::weighted(0.1, arb_junk()),
        on_fill in any::<bool>(),
    ) {
        let mut s = rich_session();
        s.execute("select.all", &json!({})).unwrap();
        let out = output(&objects, &[], junk);
        let manifest = r#"{"id":"fuzz.painted","name":"Fuzz","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{}}"#;
        install(&mut s, &wat::parse_str(tpl::returning(manifest, &out)).unwrap()).unwrap();
        let item = if on_fill { json!(0) } else { Value::Null };
        let r = catch_quiet(|| s.execute("effect.apply", &json!({"effect": "plugin.fuzz.painted", "item": item})).map(|_| ()));
        if let Err(msg) = r {
            return Err(TestCaseError::fail(format!("panicked on {out}: {msg}")));
        }
        renders(&s, &out)?;
        let r = catch_quiet(|| s.execute("effect.expandAppearance", &json!({})).map(|_| ()));
        if let Err(msg) = r {
            return Err(TestCaseError::fail(format!("expanding panicked on {out}: {msg}")));
        }
        renders(&s, &out)?;
    }

    /// A live effect that declares `appearanceOutput` returning pieces whose own looks, and their
    /// first fill's, are hostile, on objects or on a fill: drawing, export and Expand Appearance
    /// never crash.
    #[test]
    fn hostile_piece_looks_never_crash(
        objects in prop::collection::vec((arb_object(), arb_look(), prop::option::of(arb_look())), 0..4),
        on_fill in any::<bool>(),
    ) {
        let mut s = rich_session();
        s.execute("select.all", &json!({})).unwrap();
        let pieces: Vec<(Option<usize>, Value)> = objects
            .into_iter()
            .map(|((_, mut o), look, fill_look)| {
                if let Some(m) = o.as_object_mut() {
                    m.remove("name");
                    m.extend(look);
                    if let (Some(fl), Some(Value::Array(fills))) = (fill_look, m.get_mut("fills"))
                        && let Some(first) = fills.first_mut()
                    {
                        let mut row = Map::new();
                        row.insert("paint".into(), first.take());
                        row.extend(fl);
                        *first = Value::Object(row);
                    }
                }
                (None, o)
            })
            .collect();
        let out = output(&pieces, &[], None);
        let manifest = r#"{"id":"fuzz.looks","name":"Fuzz","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{}}"#;
        install(&mut s, &wat::parse_str(tpl::returning(manifest, &out)).unwrap()).unwrap();
        let item = if on_fill { json!(0) } else { Value::Null };
        let r = catch_quiet(|| s.execute("effect.apply", &json!({"effect": "plugin.fuzz.looks", "item": item})).map(|_| ()));
        if let Err(msg) = r {
            return Err(TestCaseError::fail(format!("panicked on {out}: {msg}")));
        }
        renders(&s, &out)?;
        let r = catch_quiet(|| s.execute("effect.expandAppearance", &json!({})).map(|_| ()));
        if let Err(msg) = r {
            return Err(TestCaseError::fail(format!("expanding panicked on {out}: {msg}")));
        }
        renders(&s, &out)?;
    }

    /// An importer's hostile output (`document.open`) either opens a document that renders and
    /// exports, or is an error that opens nothing.
    #[test]
    fn hostile_importer_output_never_crashes(
        objects in prop::collection::vec(arb_object(), 0..5),
        junk in prop::option::weighted(0.1, arb_junk()),
    ) {
        let mut s = Session::new();
        let out = output(&objects, &[], junk);
        install(&mut s, &wat::parse_str(tpl::returning(&tpl::importer("fuzz.importer", r#"["fzi"]"#, "{}"), &out)).unwrap()).unwrap();
        let r = catch_quiet(|| s.execute("document.open", &json!({"name": "x.fzi", "dataBase64": ""})).map(|_| ()));
        match r {
            Err(msg) => return Err(TestCaseError::fail(format!("panicked on {out}: {msg}"))),
            Ok(Err(e @ EngineError::Internal { .. })) => return Err(TestCaseError::fail(format!("the host panicked on {out}: {e}"))),
            Ok(Err(_)) => prop_assert!(s.documents().is_empty(), "a failed open opened a document: {}", out),
            Ok(Ok(())) => renders(&s, &out)?,
        }
    }

    #[test]
    fn bulk_memory_plugins_never_crash(case in arb_bulk_case(), fuel in arb_fuel()) {
        let r = catch_quiet(|| run_bulk(case, fuel)).map_err(|msg| TestCaseError::fail(format!("panicked on {case:?}: {msg}")))?;
        let in_bounds = case.in_bounds(case.end());
        let ample = fuel == Fuel::Default && case.fuel() <= FUEL_SLICE / 4;
        match &r {
            Ok(_) => prop_assert!(in_bounds, "{:?} ran out of bounds without a trap", case),
            Err(Error::Trap(e)) => prop_assert!(!in_bounds && !e.contains("panicked"), "{:?} trapped: {}", case, e),
            Err(Error::Limit(e)) => prop_assert!(fuel != Fuel::Default || (in_bounds && !ample), "{:?} hit a limit: {}", case, e),
            Err(e) => return Err(TestCaseError::fail(format!("{case:?} failed: {e}"))),
        }
        if ample {
            prop_assert!(r.is_ok() == in_bounds, "{:?} gave {:?}", case, r.err());
        }

        let mut s = rich_session();
        s.execute("select.all", &json!({})).unwrap();
        install(&mut s, &wat::parse_str(case.wat(&tpl::manifest("fuzz.bulk", "filter", "{}"))).unwrap()).unwrap();
        let before = s.doc().unwrap().doc.clone();
        match catch_quiet(|| s.execute("plugin.run", &json!({"id": "fuzz.bulk"})).map(|_| ())) {
            Err(msg) => return Err(TestCaseError::fail(format!("panicked on {case:?}: {msg}"))),
            Ok(Err(e @ EngineError::Internal { .. })) => return Err(TestCaseError::fail(format!("the host panicked on {case:?}: {e}"))),
            Ok(Err(_)) => prop_assert!(s.doc().unwrap().doc == before, "a failed run changed the document: {:?}", case),
            Ok(Ok(())) => {}
        }
        renders(&s, &format!("{case:?}"))?;
    }

    #[test]
    fn mutated_and_garbage_modules_never_crash(
        flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
        cut in prop::option::of(any::<prop::sample::Index>()),
        garbage in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let mut bytes = DESATURATE.to_vec();
        for (i, b) in &flips {
            let i = i.index(bytes.len());
            bytes[i] = *b;
        }
        if let Some(c) = cut {
            bytes.truncate(c.index(bytes.len()));
        }
        let mut s = rich_session();
        s.execute("select.all", &json!({})).unwrap();
        // A module whose `vc_manifest` custom section holds the garbage.
        let section = tpl::custom_section(vectorcraft_plugins::manifest::MANIFEST_SECTION, &garbage);
        let sectioned = tpl::with_field(&tpl::module(&tpl::manifest("fuzz.section", "filter", "{}"), tpl::ECHO, "", 1), &section).unwrap();
        let sectioned = wat::parse_str(sectioned).unwrap();
        for module in [bytes, [b"\0asm\x01\0\0\0".as_slice(), &garbage].concat(), garbage.clone(), sectioned] {
            let r = catch_quiet(|| {
                if let Ok(info) = install(&mut s, &module) {
                    let _ = s.execute("plugin.run", &json!({"id": info["id"]}));
                }
            });
            prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
        }
        renders(&s, "after mutated modules")?;
    }

    /// Manifests with hostile `permissions`, `api`, names and `extensions` (unknown, reserved and
    /// repeated permissions, junk of every type, control and bidirectional override characters,
    /// extensions missing, dotted, mixed-case, repeated, too long or too many) parse to an error
    /// or to a manifest whose permissions and extensions fit its kind, and installing one with a
    /// junk `grant` ends as an error or an install, never a panic. A prompt never shows a hidden
    /// character from the name.
    #[test]
    fn hostile_manifest_permissions_never_crash(
        kind in prop::sample::select(vec!["filter", "effect", "exporter", "importer"]),
        names in prop::collection::vec(
            prop_oneof![
                prop::sample::select(vec![
                    "doc.read", "doc.write", "state", "effect.render", "export.write", "import.read", "progress", "ui.panel", "files.read", "",
                ]),
                Just("doc.read\u{202E}"),
                Just("\u{0007}"),
            ],
            0..6,
        ),
        permissions in prop::option::weighted(0.8, prop_oneof![Just(Value::Null), arb_junk()]),
        api in prop_oneof![2 => Just(json!(1)), 1 => Just(json!(2)), 1 => arb_junk()],
        name in prop_oneof![3 => "[a-z\u{202E}\u{2066}\u{200F} ]{1,64}", 1 => "[a-z\u{202E}\u{2066}\u{0007}\u{200F} ]{1,80}"],
        grant in prop_oneof![
            Just(Value::Null),
            arb_junk(),
            Just(json!(["doc.read", "doc.write", "state", "effect.render", "export.write", "import.read", "progress"]))
        ],
        extensions in prop::option::weighted(0.5, arb_extensions()),
    ) {
        let mut m = json!({"id": "fuzz.permissions", "name": name, "kind": kind, "api": api});
        // Hostile extensions come with a valid `api` and no `permissions`, so the parse reaches
        // them. The other half of the cases keep a valid list and reach the other fields.
        let hostile_extensions = extensions.is_some();
        match extensions {
            None if matches!(kind, "exporter" | "importer") => m["extensions"] = json!(["fz"]),
            None | Some(None) => {}
            Some(Some(hostile)) => m["extensions"] = hostile,
        }
        if hostile_extensions {
            m["api"] = json!(1);
        } else {
            m["permissions"] = match permissions {
                Some(Value::Null) | None => json!(names),
                Some(junk) => junk,
            };
        }
        let text = m.to_string();
        let parsed = catch_quiet(|| vectorcraft_plugins::Manifest::parse(text.as_bytes()));
        let parsed = parsed.map_err(|msg| TestCaseError::fail(format!("panicked on {text}: {msg}")))?;
        if let Ok(man) = &parsed {
            prop_assert!(man.permissions().iter().all(|p| p.applies(man.kind, !man.commands.is_empty())), "{}", text);
            let exts = &man.extensions;
            if matches!(man.kind, Kind::Exporter | Kind::Importer) {
                prop_assert!((1..=8).contains(&exts.len()), "{}", text);
                prop_assert!(exts.iter().all(|e| (1..=16).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())), "{}", text);
                prop_assert!(exts.iter().enumerate().all(|(i, e)| !exts[..i].contains(e)), "{}", text);
            } else {
                prop_assert!(exts.is_empty(), "{}", text);
            }
            let shown = vectorcraft_plugins::permissions::display_text(&man.name, vectorcraft_plugins::permissions::MAX_SHOWN_NAME);
            prop_assert!(!shown.chars().any(|c| c.is_control() || matches!(c, '\u{202E}' | '\u{2066}' | '\u{200F}')), "{}", shown);
            prop_assert!(shown.chars().count() <= vectorcraft_plugins::permissions::MAX_SHOWN_NAME);
        }
        let mut s = rich_session();
        s.allow_plugin_grants_from_requests();
        let module = wat::parse_str(tpl::returning(&text, r#"{"objects":[]}"#)).unwrap();
        let data = vectorcraft_format::base64_encode(&module);
        let r = catch_quiet(|| {
            let _ = s.execute("plugin.inspect", &json!({"dataBase64": data}));
            s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant})).is_ok()
        });
        let installed = r.map_err(|msg| TestCaseError::fail(format!("panicked installing {text}: {msg}")))?;
        prop_assert!(!installed || parsed.is_ok(), "a manifest that doesn't parse installed: {}", text);
        vectorcraft_plugins::registry::remove("fuzz.permissions");
        vectorcraft_plugins::registry::revoke("fuzz.permissions");
    }

    /// Manifests with hostile `commands` (junk of every type, bad and repeated ids, labels with
    /// control and bidirectional override characters, a `menu` of any shape naming any menu or
    /// context menu, junk parameters) at API level 1 or 2 parse to an error or to commands whose
    /// menu labels show no hidden character and that sit under Plug-ins, or at level 2 in one of the
    /// menus a manifest may name, with the plug-in's name, and in at most the capped number of
    /// context menu items; installing one and running each of its commands ends as an
    /// error or an edit, never a panic, and the document then renders and exports.
    #[test]
    fn hostile_manifest_commands_never_crash(
        kind in prop::sample::select(vec!["filter", "effect", "exporter", "importer"]),
        entries in prop::collection::vec(
            prop_oneof![
                3 => (
                    prop_oneof![Just(json!("grow")), Just(json!("a_1")), Just(json!("Grow")), Just(json!("")), Just(json!("a.b")), arb_junk()],
                    prop_oneof![
                        3 => "[a-zA-Z\u{202E}\u{2066}\u{200F} ]{0,70}".prop_map(Value::from),
                        1 => "[a-z\u{0007}\n]{1,8}".prop_map(Value::from),
                        1 => arb_junk(),
                    ],
                    prop_oneof![
                        Just(Value::Null),
                        Just(json!("File")),
                        Just(json!({"path": ["Select"], "after": "Inverse"})),
                        Just(json!({"path": ["Object", "Path"]})),
                        Just(json!({"path": ["File"]})),
                        Just(json!({"path": ["Select"], "after": "\u{202E}Inverse"})),
                        arb_junk().prop_map(|j| json!({"path": j})),
                        arb_junk().prop_map(|j| json!({"path": ["Select"], "after": j})),
                        Just(json!({"context": [{"menu": "canvas", "when": "typeObject"}, {"menu": "layers", "when": "layerRow"}]})),
                        Just(json!({"context": [{"menu": "canvas", "when": "layerRow"}]})),
                        arb_junk().prop_map(|j| json!({"context": j})),
                        arb_junk().prop_map(|j| json!({"context": [{"menu": "layers", "when": j}]})),
                        arb_junk().prop_map(|j| json!({"path": ["Select"], "context": [j]})),
                        arb_junk(),
                    ],
                    prop_oneof![Just(Value::Null), Just(json!({"by": {"type": "number", "min": 0, "max": 10, "default": 2}})), arb_junk()],
                )
                    .prop_map(|(id, label, menu, params)| {
                        let mut c = json!({"id": id, "label": label});
                        if !menu.is_null() {
                            c["menu"] = menu;
                        }
                        if !params.is_null() {
                            c["params"] = params;
                        }
                        c
                    }),
                1 => arb_junk(),
            ],
            0..5,
        ),
        junk in prop::option::weighted(0.1, arb_junk()),
        given in prop_oneof![Just(json!({})), Just(json!({"by": 3})), arb_junk()],
        api in 1u32..=2,
    ) {
        let mut m = json!({"id": "fuzz.commands", "name": "Fuzz \u{202E}Commands", "kind": kind, "api": api});
        if matches!(kind, "exporter" | "importer") {
            m["extensions"] = json!(["fz"]);
        }
        m["commands"] = junk.unwrap_or(json!(entries));
        let text = m.to_string();
        let parsed = catch_quiet(|| vectorcraft_plugins::Manifest::parse(text.as_bytes()));
        let parsed = parsed.map_err(|msg| TestCaseError::fail(format!("panicked on {text}: {msg}")))?;
        if let Ok(man) = &parsed {
            for c in &man.commands {
                let shown = c.shown_label();
                prop_assert!(!shown.chars().any(|ch| ch.is_control() || matches!(ch, '\u{202E}' | '\u{2066}' | '\u{200F}')), "{}", shown);
                prop_assert!(shown.chars().count() <= vectorcraft_plugins::permissions::MAX_SHOWN_NAME);
                let placed = c.menu_label(&man.name);
                prop_assert!(!placed.chars().any(|ch| ch.is_control() || matches!(ch, '\u{202E}' | '\u{2066}' | '\u{200F}')), "{}", placed);
                if let Some(place) = &c.place {
                    prop_assert!(api >= 2 && vectorcraft_plugins::manifest::MENU_PLACES.contains(&place.path), "{:?}", place);
                    prop_assert!(placed.ends_with(')') && placed.len() > shown.len(), "a placed item names its plug-in: {}", placed);
                }
                prop_assert!(api >= 2 || c.context.is_empty(), "level 1 lists no context menu: {:?}", c.context);
                prop_assert!(c.context.iter().all(|p| p.menu == vectorcraft_plugins::ContextMenu::Layers || p.when != Some(vectorcraft_plugins::ContextWhen::LayerRow)));
            }
            for menu in [vectorcraft_plugins::ContextMenu::Canvas, vectorcraft_plugins::ContextMenu::Layers] {
                prop_assert!(man.context_commands(menu).count() <= vectorcraft_plugins::manifest::MAX_CONTEXT_COMMANDS);
            }
        }
        let mut s = rich_session();
        s.execute("select.all", &json!({})).unwrap();
        let module = wat::parse_str(tpl::returning(&text, r#"{"objects":[]}"#)).unwrap();
        let r = catch_quiet(|| {
            let mut ran = vec![];
            if install(&mut s, &module).is_ok() {
                for c in s.commands().into_iter().filter(|c| c.id.starts_with("plugin.fuzz.commands.")) {
                    ran.push((c.id, c.menu.clone()));
                    let _ = s.execute(c.id, &given);
                }
            }
            ran
        });
        let ran = r.map_err(|msg| TestCaseError::fail(format!("panicked running {text}: {msg}")))?;
        prop_assert!(ran.is_empty() || parsed.is_ok(), "a manifest that doesn't parse installed: {}", text);
        for (id, menu) in &ran {
            let submenu = menu.len() == 3 && menu[1] == "Plug-ins" && matches!(menu[0], "Object" | "Effect");
            let place = api >= 2 && vectorcraft_plugins::manifest::MENU_PLACES.contains(&menu.as_slice());
            prop_assert!(submenu || place, "{id}: {menu:?}");
        }
        renders(&s, "after hostile commands")?;
        vectorcraft_plugins::registry::remove("fuzz.commands");
    }

    /// A plug-in of API level 2 that calls the host imports with hostile arguments (any progress
    /// counts, any log level, pointers and lengths in and out of its memory, text that isn't
    /// UTF-8) runs to an error or an output, never a panic, and its report stays within the caps.
    #[test]
    fn hostile_host_import_arguments_never_crash(
        calls in prop::collection::vec(
            prop_oneof![
                (any::<i64>(), any::<i64>()).prop_map(|(d, t)| format!("(call $vc_progress (i64.const {d}) (i64.const {t}))")),
                Just("(drop (call $vc_cancelled))".to_string()),
                (prop_oneof![any::<i32>(), -1..5i32], prop_oneof![any::<i32>(), 0x1ff00..0x20100i32], prop_oneof![any::<i32>(), 0..5000i32])
                    .prop_map(|(l, p, n)| format!("(drop (call $vc_log (i32.const {l}) (i32.const {p}) (i32.const {n})))")),
            ],
            0..24,
        ),
        bytes in prop::collection::vec(any::<u8>(), 0..64),
        effect in any::<bool>(),
    ) {
        use vectorcraft_plugins::host::{LOG_TRUNCATED, MAX_LOG_BYTES, MAX_LOG_LINE, MAX_LOG_LINES};
        let manifest = if effect {
            r#"{"id":"fuzz.host","name":"F","kind":"effect","api":2,"permissions":["doc.read","effect.render","progress"]}"#
        } else {
            r#"{"id":"fuzz.host","name":"F","kind":"filter","api":2,"permissions":["doc.read","doc.write","progress"]}"#
        };
        let text: String = bytes.iter().map(|b| format!("\\{b:02x}")).collect();
        let imports = format!(r#"{} (data (i32.const 0x2000) "{text}")"#, tpl::HOST_IMPORTS);
        let wasm = wat::parse_str(tpl::with_imports(manifest, &imports, &calls.concat(), r#"{"objects":[]}"#)).unwrap();
        let r = catch_quiet(|| {
            let p = vectorcraft_plugins::Plugin::load(&wasm, vectorcraft_plugins::Limits::default())?;
            let token = vectorcraft_doc::cancel::CancelToken::new();
            let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(|_, _, _| {});
            Ok::<_, vectorcraft_plugins::Error>(vectorcraft_doc::cancel::scope(&token, Some(sink), || p.run_reporting(b"{\"objects\":[]}", b"{}", p.limits())))
        });
        let r = r.map_err(|msg| TestCaseError::fail(format!("panicked on {calls:?}: {msg}")))?;
        let (out, report) = r.map_err(|e| TestCaseError::fail(format!("refused at load: {e}")))?;
        prop_assert!(out.is_ok(), "{:?}", out);
        prop_assert!(report.lines.len() <= MAX_LOG_LINES + 1);
        prop_assert!(report.lines.iter().all(|l| l.text.chars().count() <= MAX_LOG_LINE));
        prop_assert!(report.lines.iter().filter(|l| l.text != LOG_TRUNCATED).map(|l| l.text.len()).sum::<usize>() <= MAX_LOG_BYTES);
        if let Some((done, total)) = report.progress {
            prop_assert!(total == 0 || done <= total);
        }
    }

    /// Manifests with hostile `inputs` (unknown, repeated and oddly cased kinds, long lists, junk of
    /// every type) with any `api`, kind and permissions parse to an error or to a filter at `api` 2
    /// or later asking for each kind once, whose `permissions` list `doc.read` so that installing
    /// it asks for approval. One that installs and echoes its input on a document
    /// with type, images and symbols leaves the document as it was, and it still renders.
    #[test]
    fn hostile_manifest_inputs_never_crash(
        kind in prop::sample::select(vec!["filter", "effect", "exporter"]),
        names in prop::collection::vec(prop::sample::select(vec!["type", "image", "symbolInstance", "Type", "text", "path", ""]), 0..6),
        long in prop::option::weighted(0.1, 4usize..300),
        inputs in prop::option::weighted(0.8, prop_oneof![Just(Value::Null), arb_junk()]),
        api in prop_oneof![2 => Just(json!(2)), 1 => Just(json!(1)), 1 => Just(json!(3)), 1 => arb_junk()],
        permissions in prop_oneof![Just(Value::Null), Just(json!([])), Just(json!(["doc.read", "doc.write"])), Just(json!(["doc.write"]))],
    ) {
        let mut m = json!({"id": "fuzz.inputs", "name": "Inputs", "kind": kind, "api": api});
        if kind == "exporter" {
            m["extensions"] = json!(["fz"]);
        }
        if !permissions.is_null() {
            m["permissions"] = permissions;
        }
        m["inputs"] = match (inputs, long) {
            (_, Some(n)) => json!(vec!["image"; n]),
            (Some(Value::Null) | None, None) => json!(names),
            (Some(junk), None) => junk,
        };
        let text = m.to_string();
        let parsed = catch_quiet(|| vectorcraft_plugins::Manifest::parse(text.as_bytes()));
        let parsed = parsed.map_err(|msg| TestCaseError::fail(format!("panicked on {text}: {msg}")))?;
        if let Ok(man) = &parsed {
            let kinds = man.input_kinds();
            prop_assert_eq!(kinds.len(), man.inputs.len(), "{}", text);
            prop_assert!(kinds.iter().enumerate().all(|(i, k)| !kinds[..i].contains(k)), "{}", text);
            prop_assert!(kinds.is_empty() || (man.kind == vectorcraft_plugins::Kind::Filter && man.api >= 2), "{}", text);
            let reads = man.permissions.as_ref().is_some_and(|p| p.iter().any(|n| n == "doc.read"));
            prop_assert!(kinds.is_empty() || (man.asks_permissions() && reads), "{}", text);
        }
        let mut s = rich_session();
        s.allow_plugin_grants_from_requests();
        let module = wat::parse_str(tpl::module(&text, tpl::ECHO, "", 1)).unwrap();
        let data = vectorcraft_format::base64_encode(&module);
        let grant = json!(["doc.read", "doc.write", "state", "effect.render", "export.write"]);
        let before = s.doc().unwrap().doc.clone();
        let r = catch_quiet(|| {
            let installed = s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant})).is_ok();
            let _ = s.execute("select.all", &json!({}));
            let ran = installed && s.execute("plugin.run", &json!({"id": "fuzz.inputs"})).is_ok();
            (installed, ran)
        });
        let (installed, ran) = r.map_err(|msg| TestCaseError::fail(format!("panicked running {text}: {msg}")))?;
        prop_assert!(!installed || parsed.is_ok(), "a manifest that doesn't parse installed: {}", text);
        if ran {
            prop_assert!(s.doc().unwrap().doc.layers == before.layers, "an echo changed the document: {}", text);
        }
        renders(&s, &text)?;
        vectorcraft_plugins::registry::remove("fuzz.inputs");
        vectorcraft_plugins::registry::revoke("fuzz.inputs");
    }

    /// Manifests with a hostile `context` (unknown, repeated and oddly cased sections, long lists,
    /// junk of every type) with any `api`, kind and permissions parse to an error or to a filter, or
    /// a live effect with commands, at `api` 3 or later asking for each section once, whose
    /// `permissions` list `doc.read` so that installing it asks for approval. One that installs and
    /// echoes its input, with or without a selection, leaves the document as it was, and it still
    /// renders.
    #[test]
    fn hostile_manifest_context_never_crash(
        kind in prop::sample::select(vec!["filter", "effect", "exporter"]),
        commands in any::<bool>(),
        names in prop::collection::vec(prop::sample::select(vec!["settings", "artboards", "layers", "swatches", "Layers", "document", ""]), 0..6),
        long in prop::option::weighted(0.1, 5usize..300),
        context in prop::option::weighted(0.8, prop_oneof![Just(Value::Null), arb_junk()]),
        api in prop_oneof![2 => Just(json!(3)), 1 => Just(json!(2)), 1 => Just(json!(4)), 1 => arb_junk()],
        permissions in prop_oneof![Just(Value::Null), Just(json!([])), Just(json!(["doc.read", "doc.write"])), Just(json!(["doc.read", "effect.render"])), Just(json!(["doc.write"]))],
        select in any::<bool>(),
    ) {
        let mut m = json!({"id": "fuzz.context", "name": "Context", "kind": kind, "api": api});
        if kind == "exporter" {
            m["extensions"] = json!(["fz"]);
        }
        if commands {
            m["commands"] = json!([{"id": "c", "label": "C"}]);
        }
        if !permissions.is_null() {
            m["permissions"] = permissions;
        }
        m["context"] = match (context, long) {
            (_, Some(n)) => json!(vec!["layers"; n]),
            (Some(Value::Null) | None, None) => json!(names),
            (Some(junk), None) => junk,
        };
        let text = m.to_string();
        let parsed = catch_quiet(|| vectorcraft_plugins::Manifest::parse(text.as_bytes()));
        let parsed = parsed.map_err(|msg| TestCaseError::fail(format!("panicked on {text}: {msg}")))?;
        if let Ok(man) = &parsed {
            let sections = man.context_sections();
            prop_assert_eq!(sections.len(), man.context.len(), "{}", text);
            prop_assert!(sections.iter().enumerate().all(|(i, k)| !sections[..i].contains(k)), "{}", text);
            let kind_ok = man.kind == Kind::Filter || (man.kind == Kind::Effect && !man.commands.is_empty());
            prop_assert!(sections.is_empty() || (kind_ok && man.api >= 3), "{}", text);
            let reads = man.permissions.as_ref().is_some_and(|p| p.iter().any(|n| n == "doc.read"));
            prop_assert!(sections.is_empty() || (man.asks_permissions() && reads), "{}", text);
        }
        let mut s = rich_session();
        s.allow_plugin_grants_from_requests();
        let module = wat::parse_str(tpl::module(&text, tpl::ECHO, "", 1)).unwrap();
        let data = vectorcraft_format::base64_encode(&module);
        let grant = json!(["doc.read", "doc.write", "state", "effect.render", "export.write"]);
        let before = s.doc().unwrap().doc.clone();
        let r = catch_quiet(|| {
            let installed = s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant})).is_ok();
            let _ = s.execute(if select { "select.all" } else { "select.none" }, &json!({}));
            let ran = installed && s.execute("plugin.run", &json!({"id": "fuzz.context"})).is_ok();
            if installed {
                for c in s.commands().into_iter().filter(|c| c.id.starts_with("plugin.fuzz.context.")) {
                    let _ = s.execute(c.id, &json!({}));
                }
            }
            (installed, ran)
        });
        let (installed, ran) = r.map_err(|msg| TestCaseError::fail(format!("panicked running {text}: {msg}")))?;
        prop_assert!(!installed || parsed.is_ok(), "a manifest that doesn't parse installed: {}", text);
        if ran {
            prop_assert!(s.doc().unwrap().doc.layers == before.layers, "an echo changed the document: {}", text);
        }
        renders(&s, &text)?;
        vectorcraft_plugins::registry::remove("fuzz.context");
        vectorcraft_plugins::registry::revoke("fuzz.context");
    }

    /// A plug-in that calls the storage imports with hostile keys (`..`, separators, device names,
    /// control characters, too long), values, lengths up to about 1 MiB and pointers in and out of
    /// its memory runs to an output, or on a small budget to its instruction budget, never a panic;
    /// every call returns a length or a storage code, and the settings and cache of another plug-in
    /// in the same store stay as they were.
    #[test]
    fn hostile_storage_arguments_never_crash(
        calls in prop::collection::vec(
            (
                0..6usize,
                prop_oneof![any::<i32>(), 0x1ff00..0x20100i32, Just(0x2000)],
                prop_oneof![any::<i32>(), 0..80i32],
                prop_oneof![any::<i32>(), 0x1ff00..0x20100i32, Just(0x3000)],
                prop_oneof![any::<i32>(), 0..5000i32, 0..1_100_000i32],
            ),
            0..16,
        ),
        key in prop::collection::vec(prop_oneof![Just(b'a'), Just(b'.'), Just(b'/'), Just(b'\\'), Just(b'_'), any::<u8>()], 0..80),
        fuel in prop::option::of(1_000..200_000u64),
    ) {
        use vectorcraft_plugins::host::STORAGE_BUDGET;
        use vectorcraft_plugins::storage::Meter;
        const FUNCS: [&str; 6] = ["vc_settings_get", "vc_settings_set", "vc_cache_read", "vc_cache_write", "vc_settings_delete", "vc_cache_clear"];
        // Each case starts with an empty store, and the store is deleted when the case ends, also
        // when it fails.
        struct Store(std::path::PathBuf);
        impl Drop for Store {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let store = Store(std::env::temp_dir().join(format!("vectorcraft-plugin-fuzz-storage-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&store.0);
        let folder = store.0.clone();
        vectorcraft_engine::store::grant_keys::keep_grant_keys_in_memory();
        let mut s = Session::new();
        s.allow_plugin_grants_from_requests();
        s.attach_plugin_store(folder.clone());
        let storing = |id: &str| format!(r#"{{"id":"{id}","name":"F","kind":"filter","api":2,"permissions":["settings","cache"]}}"#);
        let grant = json!(["settings", "cache"]);
        let other = wat::parse_str(tpl::returning(&storing("fuzz.storage.other"), r#"{"objects":[]}"#)).unwrap();
        s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&other), "grant": grant})).unwrap();
        let theirs = vectorcraft_plugins::registry::storage("fuzz.storage.other").unwrap();
        let m = &mut Meter::unlimited();
        theirs.set_setting("mine", b"kept", m).unwrap();
        theirs.set_cache_entry("mine", b"kept", m).unwrap();
        // Each call's result is checked: a length (0 or more) or one of the storage codes.
        let check = |call: String| format!("(local.set $r {call}) (if (i32.lt_s (local.get $r) (i32.const {STORAGE_BUDGET})) (then unreachable))");
        let body: String = calls
            .iter()
            .map(|&(f, kp, kl, vp, vl)| match f {
                0..4 => check(format!("(call ${} (i32.const {kp}) (i32.const {kl}) (i32.const {vp}) (i32.const {vl}))", FUNCS[f])),
                _ => check(format!("(call ${} (i32.const {kp}) (i32.const {kl}))", FUNCS[f])),
            })
            .collect();
        let text: String = key.iter().map(|b| format!("\\{b:02x}")).collect();
        let imports = format!(r#"{} (data (i32.const 0x2000) "{text}")"#, tpl::STORAGE_IMPORTS);
        // 64 more pages hold the values of the large writes.
        let wasm = wat::parse_str(tpl::with_imports(
            &storing("fuzz.storage"),
            &imports,
            &format!("(local $r i32) (drop (memory.grow (i32.const 64))) {body}"),
            r#"{"objects":[]}"#,
        ))
        .unwrap();
        // A failed case leaves its module installed, and the cases that shrink it install others
        // under the same id.
        let r = catch_quiet(|| {
            s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}))
                .map_err(|e| e.to_string())?;
            let p = vectorcraft_plugins::registry::get("fuzz.storage").ok_or("not installed")?;
            // A small budget runs out on the bytes the storage calls move.
            let limits = Limits { fuel_base: fuel.unwrap_or(p.limits().fuel_base), fuel_per_byte: 0, ..p.limits().clone() };
            p.run_limited(b"{\"objects\":[]}", b"{}", &limits).map_err(|e| e.to_string())
        });
        let out = r.map_err(|msg| TestCaseError::fail(format!("panicked on {calls:?}: {msg}")))?;
        prop_assert!(
            out.is_ok() || (fuel.is_some() && out == Err(Error::Limit("instruction budget".into()).to_string())),
            "{:?} on {:?} instructions",
            out,
            fuel
        );
        prop_assert_eq!(theirs.setting("mine", m).unwrap(), Some(b"kept".to_vec()));
        prop_assert_eq!(theirs.cache_entry("mine", m).unwrap(), Some(b"kept".to_vec()));
        prop_assert_eq!(theirs.cache_bytes(), 4);
        // The host names every file: the store holds the two modules, their grants, their folders and
        // the file windows lock while they change the store.
        let names = |dir: &std::path::Path| std::fs::read_dir(dir).unwrap().filter_map(Result::ok).map(|e| e.file_name()).collect::<Vec<_>>();
        prop_assert!(names(&folder).len() <= 5, "{:?}", names(&folder));
        prop_assert!(names(&folder.join("storage")).len() <= 2, "{:?}", names(&folder.join("storage")));
        let _ = s.execute("plugin.remove", &json!({"id": "fuzz.storage"}));
        let _ = s.execute("plugin.remove", &json!({"id": "fuzz.storage.other"}));
    }
}
