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

//! The build's context in a file (IP-02 phase 2V; decisions D02-20 and D02-21; moved to the toolkit by IP-12 phase 12A, decision D12-1): the machine, the material, the starting height and the
//! build plate, read from the attributes of the mount into [`BuildMeta::context`].
//!
//! * **One table says which attribute holds which value** ([`ContextTable`], filled by the version's layout module); the Model maps a name to a field (`BuildContext::set`), so this file names
//!   no attribute and no field.
//! * **Every value is as the file gave it.** A text is as written (an empty text is a recorded empty text); a number is a number whether the file stored it as a float or an integer; a
//!   quantity has the unit of its companion attribute where the file has one, and an unknown unit otherwise.
//! * **A placeholder is not a value** ([`ContextTable::placeholders`]): the Model's rule of the layer thickness makes the field absent and the build's origin for it says `PlaceholderDropped`
//!   with the raw spelling.
//! * **The plate keeps the vocabulary of its file**: one dimension and a shape, or three dimensions and a corner radius, and the build's origin for `plate` says which. Neither is converted into
//!   the other.
//! * **An attribute that cannot be read is reported on itself and the build opens** (the rule of decision D13-21): the value is absent, the build's origin for it is `NotRead` with the cause
//!   (the validation report makes a fault of it), and **the attribute stays in `extra`**, so nothing a file holds is dropped.

use build_log_model::{
    BuildContext, BuildMeta, Error, Origin, ParameterValue, PLATE_AS_AXES, PLATE_AS_DIMENSION,
};
use hdf5::Group;

use super::values::{optional_number, optional_text};

/// What kind of value an attribute of the context holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextKind {
    /// Text, as written.
    Text,
    /// A number, whether the file stored it as a float or as an integer, with the unit that its companion attribute states, if it has one.
    Quantity,
}

/// One attribute of the context: the attribute, the name the CDM gives its value, its kind, and the attribute that holds its unit (a quantity with none has an unknown unit).
pub type ContextRow = (
    &'static str,
    &'static str,
    ContextKind,
    Option<&'static str>,
);

/// What a version says about its context: the attributes that make it, and the values that stand for "unknown" in that version.
pub struct ContextTable {
    /// The attributes of the mount that make the build's context. The adapter says which attribute holds which name and nothing else.
    pub rows: &'static [ContextRow],
    /// The value that a version writes when it does not know a quantity, by the CDM's name of the quantity. A value that is among them is not recorded.
    pub placeholders: &'static [(&'static str, f64)],
}

/// The values of the older vocabulary of the plate, and of the current one, by the CDM's names.
const OLDER_VOCABULARY: [&str; 2] = ["plate.dimension", "plate.shape"];
const CURRENT_VOCABULARY: [&str; 4] = ["plate.x", "plate.y", "plate.z", "plate.corner_radius"];

/// Reads the context into `build`. Returns the attributes that were **typed** (each value's, and its unit's where it had one), which the build level does not keep in `extra`; an
/// attribute that was absent or that could not be read is not among them.
pub fn read(mount: &Group, build: &mut BuildMeta, table: &ContextTable) -> Vec<&'static str> {
    let mut typed = Vec::new();
    let (mut older, mut current) = (false, false);
    for &(attribute, name, kind, unit_attribute) in table.rows {
        let outcome = read_one(
            mount,
            build,
            table.placeholders,
            attribute,
            name,
            kind,
            unit_attribute,
        );
        match outcome {
            Ok(false) => continue,
            Ok(true) => {
                typed.push(attribute);
                typed.extend(unit_attribute);
            }
            Err(error) => {
                build
                    .origins
                    .record(BuildContext::origin_name(name), Origin::not_read(&error));
            }
        }
        // the attribute is in the file, whether or not it could be read: the file used that vocabulary
        older |= OLDER_VOCABULARY.contains(&name);
        current |= CURRENT_VOCABULARY.contains(&name);
    }
    // which vocabulary the plate is given in: a file that gives both says both
    let sentence = match (older, current) {
        (false, false) => None,
        (true, false) => Some(PLATE_AS_DIMENSION.to_string()),
        (false, true) => Some(PLATE_AS_AXES.to_string()),
        (true, true) => Some(format!("{PLATE_AS_DIMENSION}; {PLATE_AS_AXES}")),
    };
    if let Some(sentence) = sentence {
        build
            .origins
            .record(BuildContext::origin_name("plate"), Origin::Other(sentence));
    }
    typed
}

/// One attribute of the context: whether the file has it (and it was read), or an error that says why it could not be.
fn read_one(
    mount: &Group,
    build: &mut BuildMeta,
    all_placeholders: &[(&str, f64)],
    attribute: &str,
    name: &str,
    kind: ContextKind,
    unit_attribute: Option<&str>,
) -> Result<bool, Error> {
    match kind {
        ContextKind::Text => match optional_text(mount, attribute)? {
            None => Ok(false),
            Some(text) => {
                build.context.set(name, ParameterValue::Text(text))?;
                Ok(true)
            }
        },
        ContextKind::Quantity => {
            let Some(value) = optional_number(mount, attribute)? else {
                return Ok(false);
            };
            let unit = match unit_attribute {
                Some(unit_attribute) => optional_text(mount, unit_attribute)?,
                None => None,
            };
            let placeholders: Vec<f64> = all_placeholders
                .iter()
                .filter(|(placeholder_of, _)| *placeholder_of == name)
                .map(|(_, value)| *value)
                .collect();
            build.set_context_quantity_from_file(name, value, unit.as_deref(), &placeholders)?;
            Ok(true)
        }
    }
}
