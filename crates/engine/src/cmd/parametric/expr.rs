//! Small, bounded expression evaluator for editable point and degree values.
//! Behavior reference: Autodesk Inventor, Expression Reference for Numeric Parameters.
use super::{Result, err};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
pub type Values = BTreeMap<String, f64>;
const BAD: &str = "Use a number, parameter, or formula such as width / 2 + 8 mm.";

pub fn valid(name: &str) -> bool {
    name.len() <= 48
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(name, "pi" | "e" | "sqrt" | "abs" | "sin" | "cos" | "tan" | "min" | "max" | "floor" | "ceil" | "round")
        && unit(name).is_none()
}
pub(super) fn unit(name: &str) -> Option<f64> {
    Some(match name {
        "pt" | "px" | "deg" => 1.,
        "mm" => 72. / 25.4,
        "cm" => 72. / 2.54,
        "in" => 72.,
        "ft" => 864.,
        "m" => 72000. / 25.4,
        "rad" => 180. / PI,
        _ => return None,
    })
}
pub fn parameters(formulas: &BTreeMap<String, String>) -> Result<Values> {
    if formulas.len() > 128 {
        return Err(err("A drawing can use up to 128 parameters."));
    }
    let mut vars = Values::new();
    let mut open = BTreeSet::new();
    for name in formulas.keys() {
        if !valid(name) {
            return Err(err(format!("Invalid or reserved parameter name {name}.")));
        }
        resolve(name, formulas, &mut vars, &mut open)?;
    }
    Ok(vars)
}
fn resolve(name: &str, defs: &BTreeMap<String, String>, vars: &mut Values, open: &mut BTreeSet<String>) -> Result<f64> {
    if let Some(&v) = vars.get(name) {
        return Ok(v);
    }
    let s = defs.get(name).ok_or_else(|| err(format!("Unknown parameter {name}.")))?;
    if open.len() >= 20 || !open.insert(name.to_string()) {
        return Err(err(format!("Circular or overly deep reference to {name}.")));
    }
    let v = parse(s, &mut |id| resolve(id, defs, vars, open))?;
    open.remove(name);
    vars.insert(name.to_owned(), v);
    Ok(v)
}
pub fn value(s: &str, vars: &Values) -> Result<f64> {
    parse(s, &mut |id| vars.get(id).copied().ok_or_else(|| err(format!("Unknown parameter {id}."))))
}
type Lookup<'a> = dyn FnMut(&str) -> Result<f64> + 'a;
pub(super) fn number_len(s: &str) -> usize {
    let mut n = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    if n > 0 && s[n..].starts_with(['e', 'E']) {
        n += 1;
        if s[n..].starts_with(['+', '-']) {
            n += 1
        }
        n += s[n..].bytes().take_while(u8::is_ascii_digit).count()
    }
    n
}

struct Parser<'a, 'b> {
    s: &'a str,
    lookup: &'b mut Lookup<'b>,
}
fn parse(s: &str, f: &mut Lookup<'_>) -> Result<f64> {
    if s.len() > 256 || !s.is_ascii() {
        return Err(err(BAD));
    }
    let mut p = Parser { s, lookup: f };
    let v = p.expr(0, 0)?;
    if !p.s.trim().is_empty() || !v.is_finite() || v.abs() > 1e10 {
        return Err(err(BAD));
    }
    Ok(v)
}
impl<'a> Parser<'a, '_> {
    fn eat(&mut self, t: char) -> bool {
        self.s = self.s.trim_start();
        if let Some(rest) = self.s.strip_prefix(t) {
            self.s = rest;
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> &'a str {
        self.s = self.s.trim_start();
        let n = self.s.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(self.s.len());
        let (word, tail) = self.s.split_at(n);
        self.s = tail;
        word
    }
    fn expr(&mut self, min: u8, depth: usize) -> Result<f64> {
        if depth > 24 {
            return Err(err("Formula nesting is too deep."));
        }
        let mut v = if self.eat('-') {
            -self.expr(5, depth + 1)?
        } else if self.eat('+') {
            self.expr(5, depth + 1)?
        } else if self.eat('(') {
            let x = self.expr(0, depth + 1)?;
            if !self.eat(')') {
                return Err(err("Missing closing parenthesis."));
            }
            x
        } else if self.s.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            let n = number_len(self.s);
            let x = self.s[..n].parse::<f64>().map_err(|_| err(BAD))?;
            self.s = &self.s[n..];
            x
        } else {
            let name = self.word();
            if name.is_empty() {
                return Err(err(BAD));
            }
            if self.eat('(') {
                let x = self.expr(0, depth + 1)?;
                let y = if self.eat(',') { Some(self.expr(0, depth + 1)?) } else { None };
                if !self.eat(')') {
                    return Err(err(BAD));
                }
                match (name, y) {
                    ("sin", None) => x.to_radians().sin(),
                    ("cos", None) => x.to_radians().cos(),
                    ("tan", None) => x.to_radians().tan(),
                    ("sqrt", None) => x.sqrt(),
                    ("abs", None) => x.abs(),
                    ("round", None) => x.round(),
                    ("floor", None) => x.floor(),
                    ("ceil", None) => x.ceil(),
                    ("min", Some(y)) => x.min(y),
                    ("max", Some(y)) => x.max(y),
                    _ => return Err(err("Unknown function or incorrect arguments.")),
                }
            } else {
                match name {
                    "pi" => PI,
                    "e" => std::f64::consts::E,
                    _ => (self.lookup)(name)?,
                }
            }
        };
        let saved = self.s;
        if let Some(scale) = unit(self.word()) {
            v *= scale
        } else {
            self.s = saved
        }
        loop {
            self.s = self.s.trim_start();
            let Some(op) = self.s.chars().next() else { break };
            let prec = match op {
                '+' | '-' => 1,
                '*' | '/' => 3,
                '^' => 5,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.s = &self.s[1..];
            let y = self.expr(prec + u8::from(op != '^'), depth + 1)?;
            v = match op {
                '+' => v + y,
                '-' => v - y,
                '*' => v * y,
                '/' => v / y,
                _ => v.powf(y),
            };
            if !v.is_finite() {
                return Err(err("Formula has no finite result."));
            }
        }
        if v.is_finite() { Ok(v) } else { Err(err(BAD)) }
    }
}
