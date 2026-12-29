const POINTS: i64 = 592_476_268;
const PERCENT: i64 = 592_474_723;

fn hex(text: &str) -> String {
    format!("[ {} {} ]", text.len(), text.bytes().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The inside of a `/parameter-N` block: the value with the key `name` spells, of type `kind`.
fn value(name: &str, kind: &str, value: &str) -> String {
    let key = name.bytes().fold(0i64, |key, b| key * 256 + i64::from(b));
    format!("/key {key} /showInPalette 4294967295 /type ({kind}) /value {value}")
}

fn flag(name: &str, on: u8) -> String {
    value(name, "boolean", &on.to_string())
}

fn whole(name: &str, n: i64) -> String {
    value(name, "integer", &n.to_string())
}

fn choice(name: &str, n: i64) -> String {
    format!("{} /name {}", value(name, "enumerated", &n.to_string()), hex("Shown"))
}

fn real(name: &str, n: &str) -> String {
    value(name, "real", n)
}

fn measure(name: &str, n: &str, unit: i64) -> String {
    format!("{} /unit {unit}", value(name, "unit real", n))
}

fn text(name: &str, t: &str) -> String {
    value(name, "ustring", &hex(t))
}

/// A step to load: its internal name, its label (none when empty) and its recorded values.
type Step<'a> = (&'a str, &'a str, Vec<String>);

/// A set named `Values` whose one action, `A`, has `steps`.
fn set_of(steps: &[Step]) -> String {
    let events: String = steps
        .iter()
        .enumerate()
        .map(|(i, (name, label, values))| {
            let label = if label.is_empty() { String::new() } else { format!("/localizedName {} ", hex(label)) };
            let params: String = values.iter().enumerate().map(|(n, v)| format!("/parameter-{} {{ {v} }} ", n + 1)).collect();
            format!(
                "/event-{} {{ /useRulersIn1stQuadrant 0 /internalName ({name}) {label}/isOn 1 /parameterCount {} {params}}} ",
                i + 1,
                values.len()
            )
        })
        .collect();
    format!("/version 3 /name {} /action-1 {{ /name {} {events}}}", hex("Values"), hex("A"))
}

fn move_values(right: &str, up: &str, copy: u8) -> Vec<String> {
    vec![measure("hozn", right, POINTS), measure("vtcl", up, POINTS), flag("copy", copy)]
}

fn scale_values(uniform: u8, x: &str, y: &str) -> Vec<String> {
    vec![flag("unfm", uniform), flag("line", 1), measure("hozn", x, PERCENT), measure("vtcl", y, PERCENT), flag("copy", 0)]
}

fn blend_values(menu: i64, steps: i64, rota: i64) -> Vec<String> {
    vec![choice("menu", menu), whole("step", steps), choice("rota", rota)]
}

fn expand_values(object: u8, fill: u8, stroke: u8, gradient: u8) -> Vec<String> {
    vec![flag("objt", object), flag("fill", fill), flag("strk", stroke), flag("smth", gradient)]
}
