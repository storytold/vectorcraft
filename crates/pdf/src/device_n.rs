//! New alternate spaces for the DeviceN color spaces the export wrote.
//!
//! The PDF writer gives every DeviceN space a CMYK alternate. [`crate::rgb_spot`] and
//! [`crate::lab_spot`] give the spaces of their own spot inks another one: [`DeviceN::read`] finds
//! such a space and [`DeviceN::replace_alternate`] writes it again with its new tint function.

use crate::encrypt::Obj;
use crate::lab_spot::{find, pdf_name};
use crate::patch::{Patch, Xref};
use crate::syntax::{Indirect, indirect};

/// How far into an object the start of its array is looked for: past `4294967295 65535 obj`.
const HEAD: usize = 48;

/// Whether the object of `pdf` at `at` starts as one of the arrays `heads` (`[/DeviceN`), so the
/// other objects of a file need not be read.
pub(crate) fn starts_with_any(pdf: &[u8], at: usize, heads: &[&[u8]]) -> bool {
    let head = pdf.get(at..pdf.len().min(at + HEAD)).unwrap_or_default();
    heads.iter().any(|h| find(head, h, 0).is_some())
}

/// A DeviceN space whose every ink is one of a set of spot inks.
pub(crate) struct DeviceN<T> {
    /// What the set holds for each ink, in the space's order.
    pub inks: Vec<T>,
    /// The space's array in the file.
    span: (usize, usize),
    /// The object of its tint function.
    function: u32,
    /// The span of its attributes dictionary.
    attributes: Option<(usize, usize)>,
}

impl<T> DeviceN<T> {
    /// The DeviceN space object `o` is, with `spot` giving what the set holds for a colorant name;
    /// `None` for another object, and for a space with an ink outside the set.
    pub fn read(o: &Indirect, spot: impl Fn(&[u8]) -> Option<T>) -> Option<Self> {
        let Obj::Array(items) = &o.value else { return None };
        let [Obj::Name(b"DeviceN"), Obj::Array(names), _, Obj::Ref(function, _), rest @ ..] = items.as_slice() else { return None };
        let inks = names
            .iter()
            .map(|n| match n {
                Obj::Name(n) => spot(n),
                _ => None,
            })
            .collect::<Option<Vec<T>>>()?;
        let attributes = match rest.first() {
            Some(Obj::Dict { start, end, .. }) => Some((*start, *end)),
            _ => None,
        };
        Some(Self { inks, span: o.value_span, function: *function, attributes })
    }

    /// Write the space again in `patch` with `alternate` (a color space in PDF syntax) as its
    /// alternate and `function` (a dictionary or stream) in place of its tint function; `name`
    /// gives an ink's colorant name. `None` when `pdf` has no readable tint function for it.
    pub fn replace_alternate(
        self,
        patch: &mut Patch,
        (pdf, xref): (&[u8], &Xref),
        alternate: &str,
        name: impl Fn(&T) -> &str,
        function: String,
    ) -> Option<()> {
        // The PDF writer writes a tint function for each DeviceN space.
        let old = indirect(pdf, xref.offset(pdf, self.function)?)?;
        let mut array = b"[/DeviceN[".to_vec();
        self.inks.iter().for_each(|ink| array.extend(pdf_name(name(ink))));
        array.extend(format!("]{alternate} {} 0 R", self.function).bytes());
        array.extend(self.attributes.and_then(|(s, e)| pdf.get(s..e)).unwrap_or_default());
        array.push(b']');
        patch.replace(self.span.0, self.span.1, array);
        patch.replace(old.value_span.0, old.endobj, (function + "\n").into_bytes());
        Some(())
    }
}

/// The function (a stream) from the tints of `inks` to three components: each starts at 1, and an
/// ink at 100% takes the share of it given for that ink away from what the other inks leave.
/// `finish` is the code that turns the three into the alternate's components, whose intervals are
/// `range`.
pub(crate) fn mix_function(inks: &[[f32; 3]], finish: &str, range: &str) -> String {
    let n = inks.len();
    let mut code = String::from("{");
    // The stack holds the tints; each pass leaves one component above them.
    for component in 0..3 {
        code.push_str("1 ");
        for (i, ink) in inks.iter().enumerate() {
            let taken = ink.get(component).copied().unwrap_or(0.0);
            if taken != 0.0 {
                code.push_str(&format!("{} index {taken} mul 1 exch sub mul ", n - i + component));
            }
        }
    }
    code.push_str(&format!("{} 3 roll", n + 3));
    code.push_str(&" pop".repeat(n));
    code.push_str(finish);
    code.push('}');
    let domain = vec!["0 1"; n].join(" ");
    format!("<</FunctionType 4/Domain[{domain}]/Range[{range}]/Length {}>>stream\n{code}\nendstream", code.len())
}
