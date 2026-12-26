fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A red 40 × 40 pt square, copied.
fn copy_red_square(s: &mut Session) {
    let id = run(s, "shape.rectangle", json!({"x": 10, "y": 20, "width": 40, "height": 40}))["id"].clone();
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"none": true}));
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "edit.copy", json!({}));
}

fn decode(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// An EPS whose program the reader doesn't know, with an EPSI preview of 4 by 2 pixels.
const PREVIEW_EPS: &[u8] = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
    %%BeginPreview: 4 2 1 2\n% C0\n% C0\n%%EndPreview\nfrobnicate\n";

/// The paths of a legacy `.ai` program whose header names the operators' prolog without including
/// it, as clipboard data of type [`AICB`].
const LEGACY_PATHS: &[u8] = b"%!PS-Adobe-3.0\n%%Creator: a drawing app\n%%BoundingBox: 0 0 200 100\n\
    %AI3_TemplateBox: 288 384 288 384\n%%EndComments\n%%BeginProlog\n%%IncludeResource: procset Legacy_Paths 1.0 0\n%%EndProlog\n\
    %%BeginSetup\nLegacy_Paths /initialize get exec\n%%EndSetup\n\
    0 0 0 1 K\n1 w\n10 10 m\n90 10 L\n90 90 L\n10 10 L\nS\n%%Trailer\nLegacy_Paths /terminate get exec\n%%EOF\n";
