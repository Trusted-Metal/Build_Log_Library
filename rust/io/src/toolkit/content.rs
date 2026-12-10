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

//! What a file's own content says about a failure and about a type (IP-12 phase 12A; from the laser reader of IP-13 phase 13D, decision D13-21).

use build_log_model::{Error, ErrorKind, NumericType, Origin};
use hdf5::Location;

use super::values::{optional_written, Written};
use crate::hdf5::Class;

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

/// Why an attribute that should hold a number (or a text of numbers) gave none, as the snapshot says it. **An attribute that holds an empty text there is "not recorded"**
/// (`PlaceholderDropped`, with the empty text as the file spelled it): it is how a writer says that it has no value, and the file is not at fault. **Anything else is "not read"**, with what the
/// reader said (`error`): a text that is not empty, a text of spaces, several values where one belongs, a number of the wrong kind. The caller decides whether the row wants a number: a row of
/// text never fails this way, because an empty text is a value of text.
pub fn why_not_a_value(location: &Location, attribute: &str, error: &Error) -> Origin {
    if let Ok(Some(Written::Text(text))) = optional_written(location, attribute) {
        if text.is_empty() {
            return Origin::placeholder_dropped(text);
        }
    }
    Origin::not_read(error)
}

/// A value that a writer may leave as an empty text ("not recorded", see [`why_not_a_value`]) is **no value, and not a fault**, wherever a version reads it: where `read` failed about the file's
/// content and the attribute holds an empty text, the answer is `Ok(None)`, as for an attribute that is not there. **Any other failure is the read's own.** A reader that takes an attribute for a
/// second purpose (the laser's time axis takes the scanner card's sample period, which the parameters read for their own) must say the same of it as the first, or the build's validation reports
/// as a fault what the parameters call "not recorded".
pub fn empty_text_is_no_value<T>(
    read: Result<Option<T>, Error>,
    location: &Location,
    attribute: &str,
) -> Result<Option<T>, Error> {
    match read {
        Err(error)
            if is_about_the_content(&error)
                && matches!(
                    why_not_a_value(location, attribute, &error),
                    Origin::PlaceholderDropped { .. }
                ) =>
        {
            Ok(None)
        }
        other => other,
    }
}

/// Can this failure be reported on the laser or the channel it happened in? A file that is not what its version says it is can; damage to the file itself cannot.
pub fn is_about_the_content(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Corrupt { .. }
            | ErrorKind::OutOfWidth { .. }
            | ErrorKind::UnsupportedInVersion { .. }
    )
}

/// The numeric type that a class is, if it is one.
pub fn numeric_type(class: &Class) -> Result<NumericType, Error> {
    match class {
        Class::Float { bits: 32, .. } => Ok(NumericType::F32),
        Class::Float { bits: 64, .. } => Ok(NumericType::F64),
        Class::Integer {
            bits: 8,
            signed: true,
            ..
        } => Ok(NumericType::I8),
        Class::Integer {
            bits: 16,
            signed: true,
            ..
        } => Ok(NumericType::I16),
        Class::Integer {
            bits: 32,
            signed: true,
            ..
        } => Ok(NumericType::I32),
        Class::Integer {
            bits: 64,
            signed: true,
            ..
        } => Ok(NumericType::I64),
        Class::Integer {
            bits: 8,
            signed: false,
            ..
        } => Ok(NumericType::U8),
        Class::Integer {
            bits: 16,
            signed: false,
            ..
        } => Ok(NumericType::U16),
        Class::Integer {
            bits: 32,
            signed: false,
            ..
        } => Ok(NumericType::U32),
        Class::Integer {
            bits: 64,
            signed: false,
            ..
        } => Ok(NumericType::U64),
        other => Err(corrupt(format!(
            "a channel stored as {other:?}, which is not a number"
        ))),
    }
}
