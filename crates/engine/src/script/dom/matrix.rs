//! The matrix functions of `app`, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Matrix/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Application/> describe them. A matrix is a plain
//! record with the finite numbers `mValueA`, `mValueB`, `mValueC`, `mValueD`, `mValueTX` and
//! `mValueTY`; a record passed in needs only those six, and each record a function gives also has
//! the `typename` `"Matrix"`. Each function other than `isEqualMatrix` and `isSingularMatrix` gives
//! a new record, those two give a boolean, and none changes the records passed to it.
//!
//! The record maps a point `(x, y)` to `(a·x + c·y + tx, b·x + d·y + ty)`, as a PDF `cm` matrix
//! does (ISO 32000-1, 8.3.4), in script coordinates with Y up.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - `concatenateMatrix(m, n)` gives the matrix that applies `m` and then `n`; the other
//!   `concatenate…` functions apply `m` and then the rotation, scale or translation they make.
//! - Left-out arguments are 0 for a translation and an angle, and 100 for a horizontal scale; a
//!   left-out vertical scale is the horizontal one.
//! - Angles are degrees, positive counterclockwise, and quarter turns are exact.
//! - A matrix whose determinant is 0 is singular, and `invertMatrix` of one throws.
//! - `isEqualMatrix` compares the six values exactly.
//! - An argument that is not a finite number, or a matrix with a value that is not one, throws a
//!   `TypeError`; a result with a value too large for a number throws a `RangeError`.

use vectorcraft_js::{Data, HostError};
use vectorcraft_script::dom::matrix::{
    IDENTITY, Wide, determinant, difference_parts, products_difference, quotient, rotation_of, scale_of, then, translation_of, with_defaults,
};
pub(super) use vectorcraft_script::dom::matrix::{Matrix, area_scale, matrix, record, rotate, scaled, singular, translate};

use super::{Answer, Described, Host, Link, arg, method, named, returns};

/// The matrix functions of `Application`.
pub(super) fn app_members(link: &Link) -> Vec<Described> {
    let l = link;
    named(vec![
        ("getIdentityMatrix", method(l, identity), returns("Matrix", &[])),
        ("getTranslationMatrix", method(l, translation), returns("Matrix", &[("deltaX", "number"), ("deltaY", "number")])),
        ("getScaleMatrix", method(l, scale), returns("Matrix", &[("scaleX", "number"), ("scaleY", "number")])),
        ("getRotationMatrix", method(l, rotation), returns("Matrix", &[("angle", "number")])),
        ("concatenateMatrix", method(l, concatenate), returns("Matrix", &[("matrix", "Matrix"), ("secondMatrix", "Matrix")])),
        (
            "concatenateTranslationMatrix",
            method(l, concatenate_translation),
            returns("Matrix", &[("matrix", "Matrix"), ("deltaX", "number"), ("deltaY", "number")]),
        ),
        (
            "concatenateScaleMatrix",
            method(l, concatenate_scale),
            returns("Matrix", &[("matrix", "Matrix"), ("scaleX", "number"), ("scaleY", "number")]),
        ),
        ("concatenateRotationMatrix", method(l, concatenate_rotation), returns("Matrix", &[("matrix", "Matrix"), ("angle", "number")])),
        ("invertMatrix", method(l, invert), returns("Matrix", &[("matrix", "Matrix")])),
        ("isEqualMatrix", method(l, is_equal), returns("boolean", &[("matrix", "Matrix"), ("secondMatrix", "Matrix")])),
        ("isSingularMatrix", method(l, is_singular), returns("boolean", &[("matrix", "Matrix")])),
    ])
    .into_iter()
    .map(|(name, member, info)| (name, member, with_defaults(info)))
    .collect()
}

fn identity(_: &Host, _: &[Data]) -> Answer {
    record(IDENTITY)
}

fn translation(_: &Host, a: &[Data]) -> Answer {
    record(translation_of(a, 1)?)
}

fn scale(_: &Host, a: &[Data]) -> Answer {
    record(scale_of(a, 1)?)
}

fn rotation(_: &Host, a: &[Data]) -> Answer {
    record(rotation_of(a, 1)?)
}

fn concatenate(_: &Host, a: &[Data]) -> Answer {
    record(then(matrix(arg(a, 1), "matrix")?, matrix(arg(a, 2), "secondMatrix")?))
}

fn concatenate_translation(_: &Host, a: &[Data]) -> Answer {
    record(then(matrix(arg(a, 1), "matrix")?, translation_of(a, 2)?))
}

fn concatenate_scale(_: &Host, a: &[Data]) -> Answer {
    record(then(matrix(arg(a, 1), "matrix")?, scale_of(a, 2)?))
}

fn concatenate_rotation(_: &Host, a: &[Data]) -> Answer {
    record(then(matrix(arg(a, 1), "matrix")?, rotation_of(a, 2)?))
}

fn invert(_: &Host, a: &[Data]) -> Answer {
    let m = matrix(arg(a, 1), "matrix")?;
    let det = determinant(m);
    if det.m == 0.0 {
        return Err(HostError::Error("the matrix is singular and cannot be inverted".into()));
    }
    let [a, b, c, d, e, f] = m;
    // Each value is divided by the determinant before it is brought back into the range of a
    // number, and the translations are taken whole, so a finite inverse is not lost to an
    // intermediate value. Adding 0 turns -0 into 0.
    let exact_det = || difference_parts(a, d, b, c);
    let zero = Wide::of(0.0);
    let plain = |v: f64| quotient(Wide::of(v), || [Wide::of(v), zero, zero, zero], det, exact_det);
    record([
        plain(d),
        plain(0.0 - b),
        plain(0.0 - c),
        plain(a),
        quotient(products_difference(c, f, d, e), || difference_parts(c, f, d, e), det, exact_det),
        quotient(products_difference(b, e, a, f), || difference_parts(b, e, a, f), det, exact_det),
    ])
}

fn is_equal(_: &Host, a: &[Data]) -> Answer {
    Ok(Data::Bool(matrix(arg(a, 1), "matrix")? == matrix(arg(a, 2), "secondMatrix")?))
}

fn is_singular(_: &Host, a: &[Data]) -> Answer {
    Ok(Data::Bool(singular(matrix(arg(a, 1), "matrix")?)))
}
