// Copyright (c) 2026 Trusted Metal. All Rights Reserved.
//
// This source code is licensed under a proprietary Consortium Shared-Source License.
//
// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly
// limited to active corporate members of America Makes in good standing.
// Redistribution to the general public or non-members is strictly prohibited.
// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.
//
// See the accompanying LICENSE file for the full terms of this agreement.

//! The conversion of a laser's recorded volts to watts, and what refuses it (IP-30 phase 30C; decisions D30-1, D30-4, D30-5 and D30-6).
//!
//! * **Layer:** Processing. It works on Model values only, so it runs without HDF5.
//! * **Requirement:** BL-PR-03 (a value that cannot be produced says why).
//!
//! # What it does, and what it does not
//!
//! The caller gives **a conversion** ([`PowerConversion`]): an equation, a line, or "unchanged". The library evaluates it **as Vision's loader does** and decides nothing else. **Each form is
//! exactly one procedure that Vision has today** (decision D30-6):
//!
//! * **An equation** (the file's equation, or a user's polynomial): the constants are ascending coefficients `[a0, a1, a2, ...]`, evaluated by Horner's method in `f64`
//!   (`coefficients.iter().rev().fold(0.0, |acc, c| acc * x + c)`), and the result of each sample is narrowed to `f32`. A `Linear` equation is `[b, a]` (the intercept first, as the file and the
//!   Model have it); a `Polynomial` is `c0, c1, ...`. **The constants are matched by name, never by position** (the order of the list means nothing).
//! * **A line** `slope x v + intercept` (a user's linear override, or a machine's fallback): evaluated **directly** in `f64`, as Vision's own linear fallbacks are, and narrowed to `f32`. It has
//!   named fields, so there is no order to get wrong, and it is always a number that the caller supplied.
//! * **`Unchanged`** returns the values as they are, bit for bit. It is **not** an identity equation or a line of slope 1: `1 x + 0` turns a negative zero into a positive one, and Vision's
//!   pass-through does not.
//! * **No default, no choice, no machine.** The user's override, the file's equation, a machine's fallback and pass-through are built by the consumer and passed in; the library holds no number
//!   and no vendor name (decisions D30-1 and D30-5). **Which conversion applies to a laser is the consumer's policy.**
//!
//! # Why a line is not a `Linear` equation
//!
//! Vision evaluates a `LINEAR` equation of a file by Horner's method and its own linear fallbacks by the direct form. The two agree on every finite value, on a NaN's payload and on a negative
//! zero, and **differ at an infinite voltage**: Horner's first step is `0 x inf`, a NaN, where the direct form gives an infinity. No file holds an infinite voltage, but "to the last bit" holds
//! for every input only if each procedure keeps its own form. A test pins the difference.
//!
//! # What refuses a conversion
//!
//! [`PowerConverter::new`] checks a conversion **once**, so that converting a sample cannot fail, and refuses it with a [`PowerRefusal`] that says why: an algorithm that the library does not name,
//! a constant that is missing, one that the algorithm does not have, one that is given twice, or one that is not a finite number (a line's slope and intercept included). **The library does not
//! repair:** Vision's own parse of the file's text is looser (it splits on spaces as well, drops what is not a number, and evaluates any count of constants whatever the algorithm says), and the
//! reader that fills the [`Equation`] is strict; a file the reader refuses is read by Vision's own path (decision D30-2).

use std::fmt;

use build_log_model::{Equation, EquationKind};

/// What turns a laser's recorded volts into watts.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PowerConversion {
    /// Evaluate this equation: ascending coefficients by Horner's method, in `f64`, narrowed to `f32` for each sample. The form of the file's equation and of a user's polynomial.
    Equation(Equation),
    /// Evaluate `slope x v + intercept` directly, in `f64`, narrowed to `f32` for each sample. The form of Vision's own linear fallbacks: a user's linear override and a machine's rule. The
    /// numbers are the caller's, and a number that is not finite is refused.
    Line { slope: f64, intercept: f64 },
    /// Return the values as they are, bit for bit (Vision's pass-through). **Not an identity equation:** that would turn a negative zero into a positive one.
    Unchanged,
}

/// Why a conversion is refused.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PowerRefusal {
    /// The equation's algorithm is not one that the library names (`Linear` and `Polynomial`), so its constants are not named and there is nothing to evaluate.
    UnknownAlgorithm { algorithm: String },
    /// A constant that the algorithm needs is not there: `b` or `a` of a line, `c0` of a polynomial, or the first index that a polynomial skips.
    MissingConstant { name: String },
    /// A constant that the algorithm does not have (a stray name, or a polynomial index written in another form such as `c01`).
    UnexpectedConstant { name: String },
    /// Two constants have the same name.
    DuplicateConstant { name: String },
    /// A constant is not a finite number.
    NotFinite { name: String, value: f64 },
}

impl fmt::Display for PowerRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PowerRefusal::UnknownAlgorithm { algorithm } => write!(
                f,
                "the volts-to-watts algorithm `{algorithm}` is not one that the library names, so its constants cannot be evaluated"
            ),
            PowerRefusal::MissingConstant { name } => {
                write!(f, "the volts-to-watts equation has no constant `{name}`")
            }
            PowerRefusal::UnexpectedConstant { name } => write!(
                f,
                "the volts-to-watts equation has a constant `{name}` that its algorithm does not have"
            ),
            PowerRefusal::DuplicateConstant { name } => write!(
                f,
                "the volts-to-watts equation gives the constant `{name}` more than once"
            ),
            PowerRefusal::NotFinite { name, value } => write!(
                f,
                "the volts-to-watts constant `{name}` must be finite, got {value}"
            ),
        }
    }
}

impl std::error::Error for PowerRefusal {}

/// The ascending coefficients `[a0, a1, ...]` of an equation, matched by name, or why it cannot be evaluated.
fn coefficients(equation: &Equation) -> Result<Vec<f64>, PowerRefusal> {
    let linear = match &equation.kind {
        EquationKind::Linear => true,
        EquationKind::Polynomial => false,
        EquationKind::Other(algorithm) => {
            return Err(PowerRefusal::UnknownAlgorithm {
                algorithm: algorithm.clone(),
            })
        }
        other => {
            return Err(PowerRefusal::UnknownAlgorithm {
                algorithm: format!("{other:?}"),
            })
        }
    };
    // every constant is checked in the order given: a stray name, a repeat, a value that is not finite
    let mut indexed: Vec<(usize, f64)> = Vec::with_capacity(equation.constants.len());
    for constant in &equation.constants {
        let index = if linear {
            match constant.name.as_str() {
                "b" => Some(0),
                "a" => Some(1),
                _ => None,
            }
        } else {
            polynomial_index(&constant.name)
        };
        let Some(index) = index else {
            return Err(PowerRefusal::UnexpectedConstant {
                name: constant.name.clone(),
            });
        };
        if indexed.iter().any(|(seen, _)| *seen == index) {
            return Err(PowerRefusal::DuplicateConstant {
                name: constant.name.clone(),
            });
        }
        if !constant.value.is_finite() {
            return Err(PowerRefusal::NotFinite {
                name: constant.name.clone(),
                value: constant.value,
            });
        }
        indexed.push((index, constant.value));
    }
    // the constants must run from the first with none skipped, and a line needs both of its two
    indexed.sort_by_key(|(index, _)| *index);
    if let Some(position) = indexed
        .iter()
        .enumerate()
        .find_map(|(position, (index, _))| (*index != position).then_some(position))
    {
        return Err(PowerRefusal::MissingConstant {
            name: constant_name(linear, position),
        });
    }
    let needed = if linear { 2 } else { 1 };
    if indexed.len() < needed {
        return Err(PowerRefusal::MissingConstant {
            name: constant_name(linear, indexed.len()),
        });
    }
    Ok(indexed.into_iter().map(|(_, value)| value).collect())
}

/// The name of the constant at a position of the ascending coefficients: `b`, `a` for a line; `c0`, `c1`, ... for a polynomial.
fn constant_name(linear: bool, position: usize) -> String {
    if linear {
        ["b", "a"][position.min(1)].to_string()
    } else {
        format!("c{position}")
    }
}

/// The index of a polynomial constant written `c0`, `c1`, ... in its one canonical form (no sign, no leading zero), or `None`.
fn polynomial_index(name: &str) -> Option<usize> {
    let digits = name.strip_prefix('c')?;
    let index: usize = digits.parse().ok()?;
    (digits == index.to_string()).then_some(index)
}

/// Horner's method over ascending coefficients, as Vision's loader writes it: `coefficients.iter().rev().fold(0.0, |acc, c| acc * x + c)`.
fn horner(coefficients: &[f64], x: f64) -> f64 {
    coefficients.iter().rev().fold(0.0, |acc, &c| acc * x + c)
}

/// The direct form of a line, as Vision's own linear fallbacks write it: `slope * x + intercept`.
fn direct(slope: f64, intercept: f64, x: f64) -> f64 {
    slope * x + intercept
}

/// A number of a line that must be finite, or the refusal that names it.
fn finite(name: &str, value: f64) -> Result<f64, PowerRefusal> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(PowerRefusal::NotFinite {
            name: name.to_string(),
            value,
        })
    }
}

/// How a checked conversion changes a sample.
#[derive(Debug, Clone, PartialEq)]
enum Form {
    Horner(Vec<f64>),
    Line { slope: f64, intercept: f64 },
    Unchanged,
}

/// A checked conversion of one laser's power: its numbers are usable, so converting a sample cannot fail.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct PowerConverter {
    form: Form,
}

impl PowerConverter {
    /// The converter of a conversion, or the reason it cannot convert. An equation or a line is checked here, once; `Unchanged` always converts. **A line's slope is checked before its
    /// intercept.**
    pub fn new(conversion: &PowerConversion) -> Result<PowerConverter, PowerRefusal> {
        let form = match conversion {
            PowerConversion::Equation(equation) => Form::Horner(coefficients(equation)?),
            PowerConversion::Line { slope, intercept } => Form::Line {
                slope: finite("slope", *slope)?,
                intercept: finite("intercept", *intercept)?,
            },
            PowerConversion::Unchanged => Form::Unchanged,
        };
        Ok(PowerConverter { form })
    }

    /// Whether this converter returns the values as they are.
    pub fn is_unchanged(&self) -> bool {
        matches!(self.form, Form::Unchanged)
    }

    /// The watts of one sample. An equation (Horner's method) or a line (the direct form) is evaluated in `f64` and the result narrowed to `f32`; `Unchanged` returns the sample as it is.
    pub fn watts(&self, volts: f32) -> f32 {
        match &self.form {
            Form::Horner(coefficients) => horner(coefficients, f64::from(volts)) as f32,
            Form::Line { slope, intercept } => direct(*slope, *intercept, f64::from(volts)) as f32,
            Form::Unchanged => volts,
        }
    }

    /// The watts of each sample, in order.
    pub fn convert(&self, volts: &[f32]) -> Vec<f32> {
        match &self.form {
            Form::Horner(coefficients) => volts
                .iter()
                .map(|&v| horner(coefficients, f64::from(v)) as f32)
                .collect(),
            Form::Line { slope, intercept } => volts
                .iter()
                .map(|&v| direct(*slope, *intercept, f64::from(v)) as f32)
                .collect(),
            Form::Unchanged => volts.to_vec(),
        }
    }
}

/// The watts of each sample of `volts` by `conversion`, or the reason the conversion is refused. It is [`PowerConverter::new`] and [`PowerConverter::convert`] in one call.
pub fn volts_to_watts(
    volts: &[f32],
    conversion: &PowerConversion,
) -> Result<Vec<f32>, PowerRefusal> {
    Ok(PowerConverter::new(conversion)?.convert(volts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linear(b: f64, a: f64) -> PowerConversion {
        PowerConversion::Equation(
            Equation::new(EquationKind::Linear)
                .with_constant("b", b)
                .with_constant("a", a),
        )
    }

    fn polynomial(constants: &[f64]) -> PowerConversion {
        let mut equation = Equation::new(EquationKind::Polynomial);
        for (index, value) in constants.iter().enumerate() {
            equation = equation.with_constant(format!("c{index}"), *value);
        }
        PowerConversion::Equation(equation)
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|v| v.to_bits()).collect()
    }

    fn watts(conversion: &PowerConversion, volts: &[f32]) -> Vec<f32> {
        volts_to_watts(volts, conversion).expect("a usable conversion")
    }

    #[test]
    fn unchanged_returns_every_sample_with_its_bits() {
        let nan_with_payload = f32::from_bits(0x7fc0_1234);
        let subnormal = f32::from_bits(1);
        let volts = [
            0.0,
            -0.0,
            1.5,
            f32::INFINITY,
            f32::NEG_INFINITY,
            nan_with_payload,
            subnormal,
        ];
        assert_eq!(
            bits(&watts(&PowerConversion::Unchanged, &volts)),
            bits(&volts)
        );
        assert!(PowerConverter::new(&PowerConversion::Unchanged)
            .unwrap()
            .is_unchanged());
    }

    fn line(slope: f64, intercept: f64) -> PowerConversion {
        PowerConversion::Line { slope, intercept }
    }

    #[test]
    fn an_identity_is_not_unchanged_it_turns_a_negative_zero_into_a_positive_one() {
        // the reason that pass-through is its own case (D30-4), whether it is written as an equation or as a line
        for identity in [linear(0.0, 1.0), line(1.0, 0.0)] {
            let out = watts(&identity, &[-0.0]);
            assert_eq!(out[0].to_bits(), 0.0f32.to_bits(), "{identity:?}");
        }
        let untouched = watts(&PowerConversion::Unchanged, &[-0.0]);
        assert_eq!(untouched[0].to_bits(), (-0.0f32).to_bits());
    }

    #[test]
    fn a_linear_equation_is_the_intercept_first_and_the_slope_second() {
        // the file's `Volts_To_Watts_Params = "50.5, 107.5"` is W = 50.5 + 107.5 V
        assert_eq!(watts(&linear(50.5, 107.5), &[2.0]), vec![265.5]);
        assert_eq!(watts(&linear(50.5, 107.5), &[0.0]), vec![50.5]);
    }

    #[test]
    fn swapping_the_intercept_and_the_slope_changes_the_answer() {
        // a user's `slope, intercept` is not the file's `intercept, slope`: the adapter must map each by name
        let right = watts(&linear(-5.263, 105.263), &[2.0])[0];
        let swapped = watts(&linear(105.263, -5.263), &[2.0])[0];
        assert_eq!(right, (105.263f64 * 2.0 + -5.263) as f32);
        assert_ne!(right, swapped);
        assert!((right - 205.263).abs() < 1e-4 && (swapped - 94.737).abs() < 1e-4);
    }

    #[test]
    fn a_polynomial_is_ascending() {
        // c0 + c1 V + c2 V^2: 10 + 5 V + 0.5 V^2
        let p = polynomial(&[10.0, 5.0, 0.5]);
        assert_eq!(watts(&p, &[2.0, 3.0]), vec![22.0, 29.5]);
    }

    #[test]
    fn a_polynomial_of_one_constant_is_that_constant() {
        assert_eq!(watts(&polynomial(&[7.5]), &[0.0, 3.0]), vec![7.5, 7.5]);
    }

    #[test]
    fn the_constants_are_matched_by_name_not_by_position() {
        let reversed_line = PowerConversion::Equation(
            Equation::new(EquationKind::Linear)
                .with_constant("a", 107.5)
                .with_constant("b", 50.5),
        );
        assert_eq!(
            watts(&reversed_line, &[2.0]),
            watts(&linear(50.5, 107.5), &[2.0])
        );
        let shuffled = PowerConversion::Equation(
            Equation::new(EquationKind::Polynomial)
                .with_constant("c2", 0.5)
                .with_constant("c0", 10.0)
                .with_constant("c1", 5.0),
        );
        assert_eq!(watts(&shuffled, &[2.0]), vec![22.0]);
    }

    #[test]
    fn the_result_is_the_f64_value_narrowed_to_f32() {
        let volts = [0.1f32, 1.0 / 3.0, 12345.678];
        let expected: Vec<f32> = volts
            .iter()
            .map(|&v| (105.263f64 * f64::from(v) + -5.263) as f32)
            .collect();
        assert_eq!(
            bits(&watts(&linear(-5.263, 105.263), &volts)),
            bits(&expected)
        );
    }

    #[test]
    fn a_linear_equation_is_the_direct_form_on_every_finite_value() {
        // Vision's own linear fallbacks use `slope x v + intercept`; the two agree on finite values
        let volts: Vec<f32> = (0..400).map(|i| i as f32 * 0.037 - 7.3).collect();
        let expected: Vec<f32> = volts
            .iter()
            .map(|&v| (105.0f64 * f64::from(v) + 48.5) as f32)
            .collect();
        assert_eq!(bits(&watts(&linear(48.5, 105.0), &volts)), bits(&expected));
    }

    #[test]
    fn an_equation_is_a_nan_at_an_infinite_voltage_where_a_line_is_an_infinity() {
        // decision D30-6: Vision's two evaluation forms differ here, on an input that no file holds, and each procedure keeps its own form
        let infinite = [f32::INFINITY, f32::NEG_INFINITY];
        let by_horner = watts(&linear(-5.263, 105.263), &infinite);
        assert!(by_horner[0].is_nan() && by_horner[1].is_nan());
        let direct = watts(&line(105.263, -5.263), &infinite);
        assert_eq!(direct, vec![f32::INFINITY, f32::NEG_INFINITY]);
    }

    #[test]
    fn a_line_is_vision_s_direct_form_on_every_value_to_the_bit() {
        // the expression of Vision's user linear override and of its machine fallbacks, on the awkward values too
        let nan_with_payload = f32::from_bits(0x7fc0_1234);
        let volts = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.1,
            1.0 / 3.0,
            12345.678,
            f32::MAX,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            f32::INFINITY,
            f32::NEG_INFINITY,
            nan_with_payload,
        ];
        for (slope, intercept) in [(105.263, -5.263), (100.0, 0.0), (1.0, 0.0), (-2.5, 7.0)] {
            let expected: Vec<f32> = volts
                .iter()
                .map(|&v| (slope * f64::from(v) + intercept) as f32)
                .collect();
            assert_eq!(
                bits(&watts(&line(slope, intercept), &volts)),
                bits(&expected),
                "{slope} x v + {intercept}"
            );
        }
    }

    #[test]
    fn a_line_and_the_same_linear_equation_agree_on_every_finite_value() {
        // they differ only at an infinite voltage (above)
        let volts: Vec<f32> = (0..400).map(|i| i as f32 * 0.037 - 7.3).collect();
        assert_eq!(
            bits(&watts(&line(105.0, 48.5), &volts)),
            bits(&watts(&linear(48.5, 105.0), &volts))
        );
    }

    #[test]
    fn a_line_says_which_number_is_which_by_name_so_nothing_can_be_swapped() {
        // a user's `slope, intercept` is `Line { slope, intercept }`, whatever order the fields are written in
        let a = PowerConversion::Line {
            slope: 105.263,
            intercept: -5.263,
        };
        let b = PowerConversion::Line {
            intercept: -5.263,
            slope: 105.263,
        };
        assert_eq!(watts(&a, &[2.0]), watts(&b, &[2.0]));
        assert!((watts(&a, &[2.0])[0] - 205.263).abs() < 1e-4);
    }

    #[test]
    fn a_line_with_a_number_that_is_not_finite_is_refused_and_the_slope_is_checked_first() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let refusal = PowerConverter::new(&line(bad, 1.0)).unwrap_err();
            assert!(
                matches!(&refusal, PowerRefusal::NotFinite { name, .. } if name == "slope"),
                "{refusal:?}"
            );
            let refusal = PowerConverter::new(&line(1.0, bad)).unwrap_err();
            assert!(
                matches!(&refusal, PowerRefusal::NotFinite { name, .. } if name == "intercept"),
                "{refusal:?}"
            );
        }
        let both = PowerConverter::new(&line(f64::NAN, f64::NAN)).unwrap_err();
        assert!(matches!(&both, PowerRefusal::NotFinite { name, .. } if name == "slope"));
    }

    #[test]
    fn a_line_of_zero_or_a_negative_slope_converts_as_the_formula_says() {
        // not refused, as Vision does not refuse it
        assert_eq!(watts(&line(0.0, 3.5), &[1.0, 9.0]), vec![3.5, 3.5]);
        assert_eq!(watts(&line(-2.0, 1.0), &[2.0]), vec![-3.0]);
    }

    #[test]
    fn a_nan_keeps_its_payload_through_an_equation_and_through_a_line() {
        let nan = f32::from_bits(0x7fc0_1234);
        for conversion in [linear(-5.263, 105.263), line(105.263, -5.263)] {
            let out = watts(&conversion, &[nan]);
            assert_eq!(out[0].to_bits(), nan.to_bits(), "{conversion:?}");
        }
    }

    #[test]
    fn no_samples_give_no_watts() {
        assert!(watts(&linear(1.0, 2.0), &[]).is_empty());
    }

    #[test]
    fn an_algorithm_that_is_not_named_is_refused() {
        let other = PowerConversion::Equation(Equation::new(EquationKind::Other("CUBIC".into())));
        assert_eq!(
            PowerConverter::new(&other).unwrap_err(),
            PowerRefusal::UnknownAlgorithm {
                algorithm: "CUBIC".into()
            }
        );
        // even when it carries constants: they are not named
        let with_constants = PowerConversion::Equation(
            Equation::new(EquationKind::Other("CUBIC".into())).with_constant("c0", 1.0),
        );
        assert!(matches!(
            PowerConverter::new(&with_constants).unwrap_err(),
            PowerRefusal::UnknownAlgorithm { .. }
        ));
    }

    #[test]
    fn a_linear_equation_needs_both_of_its_constants() {
        let only_b =
            PowerConversion::Equation(Equation::new(EquationKind::Linear).with_constant("b", 1.0));
        assert_eq!(
            PowerConverter::new(&only_b).unwrap_err(),
            PowerRefusal::MissingConstant { name: "a".into() }
        );
        let only_a =
            PowerConversion::Equation(Equation::new(EquationKind::Linear).with_constant("a", 1.0));
        assert_eq!(
            PowerConverter::new(&only_a).unwrap_err(),
            PowerRefusal::MissingConstant { name: "b".into() }
        );
        let none = PowerConversion::Equation(Equation::new(EquationKind::Linear));
        assert_eq!(
            PowerConverter::new(&none).unwrap_err(),
            PowerRefusal::MissingConstant { name: "b".into() }
        );
    }

    #[test]
    fn a_linear_equation_with_a_stray_constant_is_refused() {
        let stray = PowerConversion::Equation(
            Equation::new(EquationKind::Linear)
                .with_constant("b", 1.0)
                .with_constant("a", 2.0)
                .with_constant("c0", 3.0),
        );
        assert_eq!(
            PowerConverter::new(&stray).unwrap_err(),
            PowerRefusal::UnexpectedConstant { name: "c0".into() }
        );
    }

    #[test]
    fn a_polynomial_must_start_at_c0_and_skip_nothing() {
        let none = PowerConversion::Equation(Equation::new(EquationKind::Polynomial));
        assert_eq!(
            PowerConverter::new(&none).unwrap_err(),
            PowerRefusal::MissingConstant { name: "c0".into() }
        );
        let no_c0 = PowerConversion::Equation(
            Equation::new(EquationKind::Polynomial).with_constant("c1", 1.0),
        );
        assert_eq!(
            PowerConverter::new(&no_c0).unwrap_err(),
            PowerRefusal::MissingConstant { name: "c0".into() }
        );
        let gap = PowerConversion::Equation(
            Equation::new(EquationKind::Polynomial)
                .with_constant("c0", 1.0)
                .with_constant("c2", 2.0),
        );
        assert_eq!(
            PowerConverter::new(&gap).unwrap_err(),
            PowerRefusal::MissingConstant { name: "c1".into() }
        );
    }

    #[test]
    fn a_polynomial_index_must_be_written_in_one_form() {
        for name in ["c01", "c+1", "c", "x1", "C1", "c-1"] {
            let odd = PowerConversion::Equation(
                Equation::new(EquationKind::Polynomial)
                    .with_constant("c0", 1.0)
                    .with_constant(name, 2.0),
            );
            assert_eq!(
                PowerConverter::new(&odd).unwrap_err(),
                PowerRefusal::UnexpectedConstant { name: name.into() },
                "{name}"
            );
        }
    }

    #[test]
    fn a_constant_given_twice_is_refused() {
        let twice = PowerConversion::Equation(
            Equation::new(EquationKind::Linear)
                .with_constant("b", 1.0)
                .with_constant("b", 2.0)
                .with_constant("a", 3.0),
        );
        assert_eq!(
            PowerConverter::new(&twice).unwrap_err(),
            PowerRefusal::DuplicateConstant { name: "b".into() }
        );
    }

    #[test]
    fn a_constant_that_is_not_finite_is_refused() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let bad = linear(1.0, value);
            let refusal = PowerConverter::new(&bad).unwrap_err();
            assert!(
                matches!(&refusal, PowerRefusal::NotFinite { name, .. } if name == "a"),
                "{refusal:?}"
            );
        }
    }

    #[test]
    fn a_huge_polynomial_index_is_refused_without_building_it() {
        let huge = PowerConversion::Equation(
            Equation::new(EquationKind::Polynomial)
                .with_constant("c0", 1.0)
                .with_constant("c4000000000", 2.0),
        );
        assert!(matches!(
            PowerConverter::new(&huge).unwrap_err(),
            PowerRefusal::MissingConstant { .. }
        ));
    }

    #[test]
    fn the_refusals_say_why_in_words() {
        let words = PowerRefusal::MissingConstant { name: "a".into() }.to_string();
        assert!(words.contains("no constant `a`"), "{words}");
        let words = PowerRefusal::UnknownAlgorithm {
            algorithm: "CUBIC".into(),
        }
        .to_string();
        assert!(words.contains("CUBIC"), "{words}");
    }
}
