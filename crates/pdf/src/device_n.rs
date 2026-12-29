//! New alternate spaces for the DeviceN color spaces the export wrote.
//!
//! The PDF writer gives every DeviceN space a CMYK alternate. [`crate::rgb_spot`] and
//! [`crate::lab_spot`] give the spaces of their own spot inks another one: [`DeviceN::read`] finds
//! such a space, and [`DeviceN::replace_alternate`] and [`DeviceN::replace_one_ink`] write it again
//! with its new tint function.

use crate::encrypt::Obj;
use crate::lab_spot::{find, pdf_name};
use crate::patch::{Patch, Xref};
use crate::syntax::{Indirect, indirect};

/// How far into an object the start of its array is looked for: past `4294967295 65535 obj`.
pub(crate) const HEAD: usize = 48;

/// The objects of `pdf` that are Separation or DeviceN spaces; `None` for one that can't be read.
pub(crate) fn ink_spaces<'a>(pdf: &'a [u8], xref: &Xref) -> impl Iterator<Item = Option<Indirect<'a>>> + use<'a> {
    let is_space = move |at: usize| {
        let head = pdf.get(at..pdf.len().min(at + HEAD)).unwrap_or_default();
        find(head, b"[/Separation", 0).is_some() || find(head, b"[/DeviceN", 0).is_some()
    };
    xref.objects(pdf).into_iter().filter(move |&(_, at)| is_space(at)).map(move |(_, at)| indirect(pdf, at))
}

/// A DeviceN space whose every ink is one of a set of spot inks.
pub(crate) struct DeviceN<T> {
    /// What the set holds for each ink, in the space's order.
    pub inks: Vec<T>,
    /// The space's array in the file.
    span: (usize, usize),
    /// Whether its alternate is DeviceCMYK or a reference to a space, which can be a CMYK one.
    may_be_cmyk: bool,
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
        let [Obj::Name(b"DeviceN"), Obj::Array(names), alternate, Obj::Ref(function, _), rest @ ..] = items.as_slice() else { return None };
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
        let may_be_cmyk = matches!(alternate, Obj::Name(b"DeviceCMYK") | Obj::Ref(..));
        Some(Self { inks, span: o.value_span, may_be_cmyk, function: *function, attributes })
    }

    /// Whether the space has a CMYK alternate: DeviceCMYK, or a reference to an ICC-based space,
    /// with a tint function of four components. `None` when `pdf` has no readable tint function for
    /// such an alternate.
    pub fn has_cmyk_alternate(&self, pdf: &[u8], xref: &Xref) -> Option<bool> {
        if !self.may_be_cmyk {
            return Some(false);
        }
        let function = indirect(pdf, xref.offset(pdf, self.function)?)?;
        // Two numbers a component.
        Some(matches!(function.value.get(b"Range"), Some(Obj::Array(range)) if range.len() == 8))
    }

    /// The space's array with `color` (an alternate and a tint function in PDF syntax) after its
    /// colorant names, which `name` gives.
    fn array(&self, pdf: &[u8], color: &str, name: impl Fn(&T) -> &str) -> Vec<u8> {
        let mut array = b"[/DeviceN[".to_vec();
        self.inks.iter().for_each(|ink| array.extend(pdf_name(name(ink))));
        array.push(b']');
        array.extend(color.bytes());
        array.extend(self.attributes.and_then(|(s, e)| pdf.get(s..e)).unwrap_or_default());
        array.push(b']');
        array
    }

    /// Write the space of one ink again in `patch` with `color`, an alternate and a tint function
    /// that is a dictionary, as the ink's Separation space has them.
    pub fn replace_one_ink(self, patch: &mut Patch, pdf: &[u8], color: &str, name: impl Fn(&T) -> &str) {
        patch.replace(self.span.0, self.span.1, self.array(pdf, color, name));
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
        let color = format!("{alternate} {} 0 R", self.function);
        patch.replace(self.span.0, self.span.1, self.array(pdf, &color, name));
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
