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

//! The parameters of a V17 laser (IP-13 phase 13H, task T13.10; decisions D13-16, D13-18, D13-21 and D13-25).
//!
//! * A laser's parameters are the calibration of its optical train, and laser N uses train N. Each value is read as the file gave it, with the unit only where the file
//!   has one; the volts-to-watts equation is named constants; a power limit that is text is not a number; a train that cannot be read is reported on its laser.
//! * Whatever is not typed is kept, below the train: the correction grids stay untyped (the question of their domain is open), and the formula images are kept opaque.
//!
//! The conformance of the six files, parameters included, is held by `v17_gate.rs`, and nothing is dropped there too. The small files here are made at test time.

mod common;

use build_log_io::adapters::v17::{self, layout};
use build_log_io::dispatch::{open, production};
use build_log_model::{
    validate_build, AttrValue, BuildMeta, EquationKind, FindingCode, GalvoProtocol, LaserKey,
    LaserParameters, NodeKind, NotReadCause, Origin, ParameterValue, Quantity, StoredClass,
    UnitSource,
};
use build_log_testkit::{miniature, miniature_path};
use common::{laser, layer, monitoring, put_array, put_scalar, put_text, temp_h5, TempH5};
use hdf5::Group;
use std::collections::BTreeMap;

fn build_of(file: &str) -> BuildMeta {
    let opened = open(production(), miniature_path(file)).expect("the file opens");
    (*opened.source().build().expect("the metadata")).clone()
}

fn parameters_of(build: &BuildMeta, number: u32) -> LaserParameters {
    build
        .laser(&LaserKey::new(format!("Laser_{number}"), number))
        .expect("the laser")
        .parameters
        .clone()
        .expect("its parameters")
}

fn value(parameters: &LaserParameters, name: &str) -> ParameterValue {
    parameters
        .values()
        .into_iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("`{name}` is not set"))
        .1
}

fn quantity(parameters: &LaserParameters, name: &str) -> Quantity {
    match value(parameters, name) {
        ParameterValue::Quantity(q) => q,
        other => panic!("`{name}` is {other:?}, not a quantity"),
    }
}

/// A file whose mount has a build id and one layer with lasers 1 and 2; `write` adds the calibration (and anything else).
fn synthetic(label: &str, write: impl FnOnce(&Group, &Group)) -> BuildMeta {
    let on_disk: TempH5 = temp_h5(label, |mount| {
        put_text(mount, layout::BUILD_ID, "a build");
        let layers = monitoring(mount);
        let first = layer(&layers, 1);
        laser(&first, 1, 5, None);
        laser(&first, 2, 5, None);
        write(mount, &first);
    });
    let file = hdf5::File::open(&on_disk.0).expect("the file opens");
    let mount = file.group("Mount").expect("the mount");
    v17::read::read_build(&mount).expect("the build reads")
}

/// The group of optical train `number`, made if it is not there.
fn train(mount: &Group, number: u32) -> Group {
    let calibration = mount
        .group(layout::CALIBRATION_DATA)
        .or_else(|_| mount.create_group(layout::CALIBRATION_DATA))
        .expect("the calibration group");
    calibration
        .create_group(&format!("{}{number}", layout::OPTICAL_TRAIN_PREFIX))
        .expect("an optical train")
}

fn light_source(train: &Group, algorithm: &str, constants: &str) -> Group {
    let light = train
        .create_group(layout::LIGHT_SOURCE)
        .expect("a light source");
    put_text(&light, layout::VOLTS_TO_WATTS_ALGORITHM, algorithm);
    put_text(&light, layout::VOLTS_TO_WATTS_PARAMS, constants);
    light
}

// ---------------------------------------------------------------- per laser, by name, with the unit only where the file has one

#[test]
fn the_scanner_and_light_source_attributes_become_parameters_per_laser() {
    let build = build_of(miniature::V17_TRIGGERED_2026_10_19);
    let (one, two) = (parameters_of(&build, 1), parameters_of(&build, 2));
    // each laser has its own train's values, paired by number, and the pairing is said to be the adapter's
    assert_eq!(
        (one.optical_train_number, two.optical_train_number),
        (Some(1), Some(2))
    );
    assert_eq!(
        one.origins.get("optical_train_number"),
        Some(&Origin::DeclaredByAdapter)
    );
    assert_eq!(
        (
            one.optics.thermal_lensing_test_passed,
            two.optics.thermal_lensing_test_passed
        ),
        (Some(false), Some(true))
    );
    // the scanner: no unit attribute, so no unit; the wavelength has one, and it is the file's
    let field = quantity(&one, "scanner.field_size_x");
    assert_eq!(field.value, 600.0);
    assert_eq!(field.unit_source, UnitSource::Unknown);
    let wavelength = quantity(&one, "light_source.wavelength");
    assert_eq!(wavelength.unit.id.as_deref(), Some("nm"));
    assert_eq!(wavelength.unit_source, UnitSource::FromFile);
    // text, whole numbers, a plain number and a protocol keep their own kinds
    assert!(one.scanner.model.as_deref().is_some_and(|m| !m.is_empty()));
    assert_eq!(one.galvo_x.actual_bit_resolution, Some(20));
    assert_eq!(one.scanner.scaling_x, Some(1.0));
    assert_eq!(one.galvo_y.protocol, Some(GalvoProtocol::Sl2100));
    assert_eq!(
        one.scanner_card.sample_period.as_ref().map(|q| q.value),
        Some(10.0)
    );
    // what the parameters typed is not also kept, and what they did not type is kept below the train
    assert!(one.extra.attribute(layout::SCAN_HEAD_MODEL).is_none());
    assert!(one.extra.node(&["Scanner".to_string()]).is_none());
    // the correction grids are typed since IP-24 phase 24B: the snapshot lists them (`v17_grids.rs`), and they are not kept as untyped nodes as well
    assert_eq!(one.grids.len(), 2);
    for name in [layout::CORRECTION_DATA, layout::INVERSE_CORRECTION_DATA] {
        assert!(
            one.extra.node(&[name.to_string()]).is_none(),
            "{name} is typed and kept as well"
        );
    }
    // and the calibration is no longer in the build's own extra, except what no laser typed
    assert!(build.extra.nodes().all(|n| n
        .path
        .get(1)
        .is_none_or(|p| !p.starts_with(layout::OPTICAL_TRAIN_PREFIX))));
}

#[test]
fn a_number_stored_as_an_integer_in_one_file_reads_as_a_number() {
    // the 2026-10-15 file has `int32` where the current output has `float32` for the same beam values
    let build = build_of(miniature::V17_OCT15);
    let waist = quantity(&parameters_of(&build, 1), "optics.waist_major");
    assert_eq!(waist.value, 66.0);
    assert_eq!(waist.unit.id.as_deref(), Some("um"));
}

#[test]
fn a_laser_with_no_optical_train_has_no_parameters_and_a_train_no_laser_uses_is_kept() {
    let build = synthetic("params-trains", |mount, _| {
        let one = train(mount, 1);
        put_text(&one, layout::METADATA, "train one");
        let three = train(mount, 3);
        put_text(&three, layout::METADATA, "train three");
    });
    let lasers = build.lasers();
    assert!(lasers[0].parameters.is_some());
    // laser 2 has no train 2: absent is absent, and nothing is said about it
    assert!(lasers[1].parameters.is_none() && lasers[1].origins.get("parameters").is_none());
    // train 3 belongs to no laser, so it is kept whole in the build's extra; train 1 is the parameters of laser 1
    let kept = build
        .extra
        .node(&["Calibration_Data".into(), "Optical_Train_3".into()])
        .expect("the train that no laser uses is kept");
    assert!(kept.attribute(layout::METADATA).is_some());
    assert!(build
        .extra
        .node(&["Calibration_Data".into(), "Optical_Train_1".into()])
        .is_none());
}

// ---------------------------------------------------------------- the equation

#[test]
fn volts_to_watts_becomes_named_constants_in_both_flavors() {
    // the current output (variable-length text): a line on the first laser and a polynomial on the second
    let gate = build_of(miniature::V17_TRIGGERED_2026_10_19);
    let line = parameters_of(&gate, 1).light_source.volts_to_watts.unwrap();
    assert_eq!(line.kind, EquationKind::Linear);
    assert_eq!(
        (line.constant("b"), line.constant("a")),
        (Some(50.5), Some(107.5))
    );
    let polynomial = parameters_of(&gate, 2).light_source.volts_to_watts.unwrap();
    assert_eq!(polynomial.kind, EquationKind::Polynomial);
    assert_eq!(
        (
            polynomial.constant("c0"),
            polynomial.constant("c1"),
            polynomial.constant("c2")
        ),
        (Some(10.0), Some(5.0), Some(0.5))
    );
    // the March files (fixed-length text) give the same names, and the names are the adapter's, which the origin says
    let march = build_of(miniature::V17_MARCH);
    let second = parameters_of(&march, 2);
    let march_line = second.light_source.volts_to_watts.as_ref().unwrap();
    assert_eq!(
        (march_line.constant("b"), march_line.constant("a")),
        (Some(48.5), Some(105.0))
    );
    assert_eq!(
        second.origins.get("light_source.volts_to_watts"),
        Some(&Origin::DeclaredByAdapter)
    );
    // the text is typed, so it is not kept as well
    assert!(second
        .extra
        .node(&["Light_Source".to_string()])
        .is_none_or(|n| n.attribute(layout::VOLTS_TO_WATTS_PARAMS).is_none()));
}

#[test]
fn an_unknown_algorithm_stays_other() {
    let build = synthetic("params-equation", |mount, _| {
        light_source(&train(mount, 1), "EXPONENTIAL", "1,2");
        // matched exactly: the same word in another case has no name either
        light_source(&train(mount, 2), "Linear", "1,2");
    });
    let first = parameters_of(&build, 1);
    let equation = first.light_source.volts_to_watts.as_ref().unwrap();
    assert_eq!(equation.kind, EquationKind::Other("EXPONENTIAL".into()));
    assert!(equation.constants.is_empty());
    // its constants are positional text that nobody can name, so they stay as they are, in the extra of the snapshot
    let kept = first.extra.node(&["Light_Source".to_string()]).unwrap();
    assert_eq!(
        kept.attribute(layout::VOLTS_TO_WATTS_PARAMS).unwrap().value,
        AttrValue::Text(vec!["1,2".into()])
    );
    assert_eq!(
        parameters_of(&build, 2)
            .light_source
            .volts_to_watts
            .unwrap()
            .kind,
        EquationKind::Other("Linear".into())
    );
}

#[test]
fn constants_that_do_not_fit_the_algorithm_leave_that_equation_without_constants_and_nothing_else_unread(
) {
    let build = synthetic("params-constants", |mount, _| {
        light_source(&train(mount, 1), layout::ALGORITHM_LINEAR, "1,2,3");
        light_source(&train(mount, 2), layout::ALGORITHM_POLYNOMIAL, "1, 2.5, 4");
    });
    // a line takes two constants: laser 1 has its parameters, its equation has its kind and no constants, and the field says why (decision D13-21, amended)
    let first = parameters_of(&build, 1);
    let equation = first
        .light_source
        .volts_to_watts
        .as_ref()
        .expect("the equation keeps its kind");
    assert_eq!(equation.kind, EquationKind::Linear);
    assert!(equation.constants.is_empty());
    match first.origins.get("light_source.volts_to_watts") {
        Some(Origin::NotRead { cause, reason }) => {
            assert_eq!(*cause, NotReadCause::Fault);
            assert!(reason.contains("constants"), "{reason}");
        }
        other => panic!("expected the reason, got {other:?}"),
    }
    // the text of the constants stays as the file has it
    let kept = first
        .extra
        .node(&["Light_Source".to_string()])
        .expect("the light source is kept");
    assert_eq!(
        kept.attribute(layout::VOLTS_TO_WATTS_PARAMS).unwrap().value,
        AttrValue::Text(vec!["1,2,3".into()])
    );
    // the laser is told too, where the report looks, and its train is not kept whole: it was read
    let one = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    assert!(one.origins.get("parameters").is_none());
    assert!(matches!(
        one.origins.get("parameters.light_source.volts_to_watts"),
        Some(Origin::NotRead { .. })
    ));
    assert!(build
        .extra
        .node(&["Calibration_Data".into(), "Optical_Train_1".into()])
        .is_none());
    // a polynomial takes as many as it is given, named by their power, and spaces around a number are not part of it
    let polynomial = parameters_of(&build, 2)
        .light_source
        .volts_to_watts
        .unwrap();
    assert_eq!(polynomial.kind, EquationKind::Polynomial);
    assert_eq!(
        (
            polynomial.constant("c0"),
            polynomial.constant("c1"),
            polynomial.constant("c2")
        ),
        (Some(1.0), Some(2.5), Some(4.0))
    );
}

// ---------------------------------------------------------------- opaque things and things that are not numbers

#[test]
fn the_formula_images_are_kept_opaque() {
    for file in [miniature::V17_TRIGGERED_2026_10_19, miniature::V17_MARCH] {
        let build = build_of(file);
        for (name, extents) in [
            ("BitsToMillimetersFormula", [660, 692, 3]),
            ("VoltsToWattsFormula", [771, 1048, 3]),
        ] {
            let image = build
                .extra
                .node(&["Calibration_Data".into(), name.into()])
                .unwrap_or_else(|| panic!("{file}: {name} is kept"));
            // a dataset kept by its extents and its element type, with the attributes of the image; its samples are not held
            assert_eq!(image.kind, NodeKind::Dataset);
            assert_eq!(image.dims.as_slice(), extents, "{file}: {name}");
            assert_eq!(
                image
                    .element
                    .as_ref()
                    .map(|e| (e.class.clone(), e.bits, e.signed)),
                Some((StoredClass::Integer, Some(8), Some(false)))
            );
            let attributes: Vec<&str> = image.attributes().map(|(n, _)| n).collect();
            assert_eq!(
                attributes,
                [
                    "CLASS",
                    "DISPLAY_ORIGIN",
                    "IMAGE_SUBCLASS",
                    "IMAGE_WHITE_IS_ZERO"
                ]
            );
        }
    }
}

#[test]
fn both_sample_period_forms_become_one_quantity() {
    let build = synthetic("params-periods", |mount, first| {
        // a number with no unit, as the scanner card of every file we hold has it; and text that has its unit in it
        for (number, written) in [(1, None), (2, Some("10us"))] {
            let card = train(mount, number)
                .create_group(layout::SCANNER_CARD)
                .unwrap();
            match written {
                None => put_array(&card, layout::SAMPLE_PERIOD, &[10.0f32]),
                Some(text) => put_text(&card, layout::SAMPLE_PERIOD, text),
            }
        }
        // the laser's time axis takes its period from the same card, so that the two cannot disagree
        let _ = first;
    });
    let at = |number: u32| {
        let laser = build
            .laser(&LaserKey::new(format!("Laser_{number}"), number))
            .unwrap();
        let axis = laser
            .layers
            .get(build_log_model::LayerId(1))
            .unwrap()
            .time_axis
            .period
            .clone();
        (
            parameters_of(&build, number).scanner_card.sample_period,
            axis,
        )
    };
    let (card, axis) = at(1);
    assert_eq!(card, axis);
    let number = card.expect("a period");
    assert_eq!(
        (number.value, number.unit_source),
        (10.0, UnitSource::Unknown)
    );
    let (card, axis) = at(2);
    assert_eq!(card, axis);
    let text = card.expect("a period");
    assert_eq!(
        (text.value, text.unit.id.as_deref(), text.unit_source),
        (10.0, Some("us"), UnitSource::FromFile)
    );
}

#[test]
fn an_empty_sample_period_is_not_recorded_and_is_no_fault_of_the_build() {
    // the scanner card's period is read twice: for the snapshot, and for the laser's time axis. Both must call an empty text "not recorded"
    let build = synthetic("params-empty-period", |mount, _| {
        let card = train(mount, 1).create_group(layout::SCANNER_CARD).unwrap();
        put_text(&card, layout::SAMPLE_PERIOD, "");
    });
    assert_eq!(
        parameters_of(&build, 1)
            .origins
            .get("scanner_card.sample_period"),
        Some(&Origin::placeholder_dropped("")),
        "the snapshot says it is not recorded"
    );
    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    let axis = &laser
        .layers
        .get(build_log_model::LayerId(1))
        .unwrap()
        .time_axis;
    assert!(axis.period.is_none(), "no period is made up");
    assert!(
        laser.origins.get("sample_period").is_none(),
        "the laser says nothing of a value that the file does not have"
    );
    let report = validate_build(&build);
    assert_eq!(
        report.count_of(FindingCode::NotRead),
        0,
        "not recorded is no finding: {report:?}"
    );
    // any other text is still a fault, told on the laser, and in the report
    let bad = synthetic("params-bad-period", |mount, _| {
        let card = train(mount, 1).create_group(layout::SCANNER_CARD).unwrap();
        put_text(&card, layout::SAMPLE_PERIOD, "ten");
    });
    let laser = bad.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    assert!(
        matches!(
            laser.origins.get("sample_period"),
            Some(Origin::NotRead {
                cause: NotReadCause::Fault,
                ..
            })
        ),
        "{:?}",
        laser.origins.get("sample_period")
    );
    assert!(validate_build(&bad).count_of(FindingCode::NotRead) >= 1);
}

#[test]
fn a_power_limit_stored_as_text_is_not_recorded_as_a_number() {
    // the current output has four limits as numbers
    let current = parameters_of(&build_of(miniature::V17_MOCK), 1);
    assert!(current.origins.get("light_source.power_limits").is_none());
    let minimum = quantity(&current, "light_source.power_min_actual");
    assert_eq!(
        (minimum.value, minimum.unit_source),
        (101.69999694824219, UnitSource::Unknown)
    );
    // the March files hold two attributes of text in which the old writer put the bytes of a number: no limit is recorded, the origin says why, and the text is kept
    for file in [miniature::V17_MARCH, miniature::V17_SPECIAL_LAYERS] {
        for number in [1, 2] {
            let march = parameters_of(&build_of(file), number);
            for name in [
                "light_source.power_min_actual",
                "light_source.power_min_nominal",
                "light_source.power_max_actual",
                "light_source.power_max_nominal",
            ] {
                assert!(
                    march.values().iter().all(|(n, _)| n.as_str() != name),
                    "{file}, laser {number}: {name} is not recorded"
                );
            }
            match march.origins.get("light_source.power_limits") {
                Some(Origin::Other(why)) => assert!(why.contains("text"), "{why}"),
                other => panic!("{file}, laser {number}: expected the reason, got {other:?}"),
            }
            let kept = march
                .extra
                .node(&["Light_Source".to_string()])
                .expect("the light source is kept");
            assert!(kept.attribute(layout::POWER_MIN).is_some());
            assert!(kept.attribute(layout::POWER_MAX).is_some());
        }
    }
}

// ---------------------------------------------------------------- words that are named, and faults

#[test]
fn the_galvo_protocol_names_the_words_in_the_files_and_keeps_any_other() {
    let build = synthetic("params-protocols", |mount, _| {
        let scanner = train(mount, 1).create_group(layout::SCANNER).unwrap();
        for (galvo, text) in [
            (layout::GALVO_X, "XY2-100"),
            (layout::GALVO_Y, "SL2-100"),
            (layout::GALVO_Z, "xy2-100"),
        ] {
            let group = scanner.create_group(galvo).unwrap();
            put_text(&group, layout::COMMUNICATION_PROTOCOL, text);
        }
    });
    let parameters = parameters_of(&build, 1);
    assert_eq!(parameters.galvo_x.protocol, Some(GalvoProtocol::Xy2100));
    assert_eq!(parameters.galvo_y.protocol, Some(GalvoProtocol::Sl2100));
    // matched exactly: the same word in another case has no name
    assert_eq!(
        parameters.galvo_z.protocol,
        Some(GalvoProtocol::Other("xy2-100".into()))
    );
}

#[test]
fn an_attribute_that_cannot_be_read_is_reported_alone_and_the_rest_of_its_train_is_read() {
    let build = synthetic("params-faults", |mount, _| {
        // a flag that is 7, and a galvo with two names for its tuning type: each is a fault in its own attribute and nowhere else
        let one = train(mount, 1);
        put_scalar(&one, layout::OPTICAL_TRAIN_MOVEABLE, 7u8);
        let scanner = one.create_group(layout::SCANNER).unwrap();
        put_array(&scanner, layout::SCANNER_FIELD_SIZE_X, &[500.0f32]);
        let two = train(mount, 2);
        let scanner = two.create_group(layout::SCANNER).unwrap();
        put_array(&scanner, layout::SCANNER_FIELD_SIZE_X, &[600.0f32]);
        let galvo = scanner.create_group(layout::GALVO_X).unwrap();
        put_text(&galvo, layout::TUNING_TYPE, "PID");
        put_text(&galvo, layout::GALVO_TUNING_TYPE, "PID");
    });
    for (number, field, why, size) in [
        (1, "optics.moveable", "only 0 and 1", 500.0),
        (2, "galvo_x.tuning_type", "two attributes", 600.0),
    ] {
        let laser = build
            .laser(&LaserKey::new(format!("Laser_{number}"), number))
            .unwrap();
        // the laser keeps its parameters: nothing else of its train is lost
        let parameters = laser.parameters.clone().expect("the parameters are read");
        assert_eq!(
            quantity(&parameters, "scanner.field_size_x").value,
            size,
            "laser {number}"
        );
        assert!(laser.origins.get("parameters").is_none(), "laser {number}");
        // the field has no value, and says why, in the snapshot and on the laser
        assert!(
            parameters.values().iter().all(|(name, _)| name != field),
            "laser {number}: {field} has no value"
        );
        for origin in [
            parameters.origins.get(field),
            laser.origins.get(&format!("parameters.{field}")),
        ] {
            match origin {
                Some(Origin::NotRead { cause, reason }) => {
                    assert_eq!(*cause, NotReadCause::Fault, "laser {number}");
                    assert!(reason.contains(why), "{reason}");
                }
                other => panic!("laser {number}: expected the reason, got {other:?}"),
            }
        }
        // no train is kept whole: both were read
        assert!(
            build
                .extra
                .node(&["Calibration_Data".into(), format!("Optical_Train_{number}")])
                .is_none(),
            "train {number}"
        );
    }
    // the attributes stay as the file has them: the flag in the snapshot, and both names of the tuning type below the galvo
    assert!(parameters_of(&build, 1)
        .extra
        .attribute(layout::OPTICAL_TRAIN_MOVEABLE)
        .is_some());
    let second = parameters_of(&build, 2);
    let galvo = second
        .extra
        .node(&[layout::SCANNER.to_string(), layout::GALVO_X.to_string()])
        .expect("the galvo's remainder is kept");
    assert!(galvo.attribute(layout::TUNING_TYPE).is_some());
    assert!(galvo.attribute(layout::GALVO_TUNING_TYPE).is_some());
    // each fault is one finding on its laser, and says which field
    let report = validate_build(&build);
    assert_eq!(report.count_of(FindingCode::NotRead), 2, "{report:?}");
    assert!(report
        .findings
        .iter()
        .any(|finding| finding.message.contains("parameters.optics.moveable")));
}

// ---------------------------------------------------------------- the writer that has no value: an empty text where a number belongs

/// The attributes of an optical train as the writer of September 2026 wrote them for a build with no beam values: every numeric attribute of the train's own group is an empty text, with
/// its unit beside it, and the scanner, the galvo, the card and the light source are as in any file.
fn write_train_without_beam_values(mount: &Group, number: u32) {
    let train = train(mount, number);
    for (attribute, unit) in [
        (
            layout::BEAM_WAIST_MAJOR,
            Some(layout::BEAM_WAIST_MAJOR_UNIT),
        ),
        (layout::BEAM_WAIST_MINOR, None),
        (layout::BEAM_WAIST_OFFSET_Z, None),
        (layout::M2_MAJOR, None),
        (layout::M2_MINOR, None),
        (layout::MAJOR_AXIS_ANGLE, None),
        (layout::THERMAL_LENSING_TEST_PASSED, None),
    ] {
        put_text(&train, attribute, "");
        if let Some(unit) = unit {
            put_text(&train, unit, "um");
        }
    }
    put_text(&train, layout::OPTICAL_TRAIN_ID, "");
    put_text(&train, layout::SCANNER_NUMBER, "");
    let scanner = train.create_group(layout::SCANNER).unwrap();
    put_array(&scanner, layout::SCANNER_FIELD_SIZE_X, &[500.0f32]);
    put_array(&scanner, layout::SCANNER_FIELD_SIZE_Y, &[500.0f32]);
    put_array(&scanner, layout::SCANNER_OFFSET_Y, &[-179.0f32]);
    let galvo = scanner.create_group(layout::GALVO_X).unwrap();
    put_array(&galvo, layout::ACTUAL_BIT_RESOLUTION, &[20i32]);
    let card = train.create_group(layout::SCANNER_CARD).unwrap();
    put_array(&card, layout::SAMPLE_PERIOD, &[10.0f32]);
    put_array(&card, layout::COMMANDED_POSITION_TIMING_OFFSET, &[39i32]);
    light_source(
        &train,
        layout::ALGORITHM_POLYNOMIAL,
        "-34.517, 54.932, -1.7049, 0.089",
    );
}

#[test]
fn an_empty_text_where_a_number_belongs_is_not_recorded_and_nothing_else_of_the_train_is_lost() {
    let build = synthetic("params-empty-numbers", |mount, _| {
        write_train_without_beam_values(mount, 1)
    });
    let parameters = parameters_of(&build, 1);
    // every emptied numeric field has no value, and says that it is not recorded, with the empty text as the file has it
    for field in [
        "optics.waist_major",
        "optics.waist_minor",
        "optics.waist_offset_z",
        "optics.m2_major",
        "optics.m2_minor",
        "optics.major_axis_angle",
        "optics.thermal_lensing_test_passed",
    ] {
        assert!(
            parameters.values().iter().all(|(name, _)| name != field),
            "{field} has no value"
        );
        assert_eq!(
            parameters.origins.get(field),
            Some(&Origin::placeholder_dropped("")),
            "{field}"
        );
    }
    // an empty text is a value where text belongs
    assert_eq!(
        value(&parameters, "optics.id"),
        ParameterValue::Text(String::new())
    );
    // everything the position and the power need is read, as in any file
    assert_eq!(quantity(&parameters, "scanner.field_size_x").value, 500.0);
    assert_eq!(quantity(&parameters, "scanner.field_size_y").value, 500.0);
    assert_eq!(quantity(&parameters, "scanner.offset_y").value, -179.0);
    assert_eq!(parameters.galvo_x.actual_bit_resolution, Some(20));
    assert_eq!(
        parameters.scanner_card.commanded_position_timing_offset,
        Some(39)
    );
    let equation = parameters.light_source.volts_to_watts.clone().unwrap();
    assert_eq!(equation.kind, EquationKind::Polynomial);
    assert_eq!(
        [
            equation.constant("c0"),
            equation.constant("c1"),
            equation.constant("c2"),
            equation.constant("c3")
        ],
        [Some(-34.517), Some(54.932), Some(-1.7049), Some(0.089)]
    );
    // the empty texts and their units stay as the file has them
    for attribute in [layout::BEAM_WAIST_MAJOR, layout::BEAM_WAIST_MAJOR_UNIT] {
        assert!(
            parameters.extra.attribute(attribute).is_some(),
            "{attribute}"
        );
    }
    assert_eq!(
        parameters
            .extra
            .attribute(layout::BEAM_WAIST_MAJOR)
            .unwrap()
            .value,
        AttrValue::Text(vec![String::new()])
    );
    // it is not a fault: the laser is told nothing, and the report finds nothing
    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    assert!(laser
        .origins
        .iter()
        .all(|(field, _)| !field.starts_with("parameters")));
    assert_eq!(
        validate_build(&build).count_of(FindingCode::NotRead),
        0,
        "{:?}",
        validate_build(&build)
    );
}

#[test]
fn text_that_is_not_empty_where_a_number_belongs_is_a_fault_of_that_attribute_alone() {
    let build = synthetic("params-text-numbers", |mount, _| {
        // `abc` is text where a number belongs, and so is a text of spaces: only an empty text is "not recorded"
        for (number, text) in [(1, "abc"), (2, " ")] {
            let train = train(mount, number);
            put_text(&train, layout::BEAM_WAIST_MAJOR, text);
            let scanner = train.create_group(layout::SCANNER).unwrap();
            put_array(&scanner, layout::SCANNER_FIELD_SIZE_X, &[500.0f32]);
        }
    });
    for number in [1, 2] {
        let parameters = parameters_of(&build, number);
        assert_eq!(quantity(&parameters, "scanner.field_size_x").value, 500.0);
        assert!(parameters
            .values()
            .iter()
            .all(|(name, _)| name != "optics.waist_major"));
        match parameters.origins.get("optics.waist_major") {
            Some(Origin::NotRead { cause, reason }) => {
                assert_eq!(*cause, NotReadCause::Fault, "laser {number}");
                assert!(reason.contains("text where a number belongs"), "{reason}");
            }
            other => panic!("laser {number}: expected a fault, got {other:?}"),
        }
        assert!(parameters
            .extra
            .attribute(layout::BEAM_WAIST_MAJOR)
            .is_some());
    }
    // one fault for each laser, on the laser, naming the field
    let report = validate_build(&build);
    assert_eq!(report.count_of(FindingCode::NotRead), 2, "{report:?}");
    assert!(report
        .findings
        .iter()
        .all(|finding| finding.message.contains("parameters.optics.waist_major")));
}

#[test]
fn each_way_that_the_equation_cannot_be_read_is_told_on_the_equation_alone() {
    // (the algorithm, the text of the constants or none, what the equation ends up with)
    let cases: [(&str, Option<&str>, Option<usize>); 5] = [
        (layout::ALGORITHM_LINEAR, Some("1,2,3"), None),
        (layout::ALGORITHM_POLYNOMIAL, Some("50.5; 107.5"), None),
        (layout::ALGORITHM_POLYNOMIAL, Some(""), None),
        (layout::ALGORITHM_LINEAR, None, None),
        (layout::ALGORITHM_POLYNOMIAL, Some("1, 2.5, 4"), Some(3)),
    ];
    let build = synthetic("params-equations", |mount, first| {
        for (index, (algorithm, text, _)) in cases.iter().enumerate() {
            let number = index as u32 + 1;
            // the fixture records lasers 1 and 2; the others are recorded here
            if number > 2 {
                laser(first, number, 5, None);
            }
            let light = train(mount, number)
                .create_group(layout::LIGHT_SOURCE)
                .unwrap();
            put_text(&light, layout::VOLTS_TO_WATTS_ALGORITHM, algorithm);
            if let Some(text) = text {
                put_text(&light, layout::VOLTS_TO_WATTS_PARAMS, text);
            }
        }
    });
    let mut faults = 0;
    for (index, (algorithm, text, constants)) in cases.iter().enumerate() {
        let number = index as u32 + 1;
        let parameters = parameters_of(&build, number);
        let equation = parameters.light_source.volts_to_watts.clone().unwrap();
        let what = format!("{algorithm} {text:?}");
        match constants {
            Some(count) => {
                assert_eq!(equation.constants.len(), *count, "{what}");
                assert_eq!(
                    parameters.origins.get("light_source.volts_to_watts"),
                    Some(&Origin::DeclaredByAdapter),
                    "{what}"
                );
            }
            None => {
                assert!(equation.constants.is_empty(), "{what}");
                match (text, parameters.origins.get("light_source.volts_to_watts")) {
                    // an empty text is the writer's "no value"
                    (Some(""), Some(origin)) => {
                        assert_eq!(origin, &Origin::placeholder_dropped(""), "{what}")
                    }
                    (_, Some(Origin::NotRead { cause, .. })) => {
                        assert_eq!(*cause, NotReadCause::Fault, "{what}");
                        faults += 1;
                    }
                    (_, other) => panic!("{what}: unexpected {other:?}"),
                }
                // the text stays as the file has it, where there is one
                if let Some(text) = text {
                    let kept = parameters
                        .extra
                        .node(&["Light_Source".to_string()])
                        .expect("the light source is kept");
                    assert_eq!(
                        kept.attribute(layout::VOLTS_TO_WATTS_PARAMS).unwrap().value,
                        AttrValue::Text(vec![(*text).to_string()]),
                        "{what}"
                    );
                }
            }
        }
    }
    // a fault is a finding on its laser; "not recorded" is none
    assert_eq!(faults, 3);
    assert_eq!(
        validate_build(&build).count_of(FindingCode::NotRead),
        faults,
        "{:?}",
        validate_build(&build)
    );
}

#[test]
fn an_algorithm_that_is_not_text_is_a_fault_of_the_equation_alone() {
    let build = synthetic("params-algorithm-number", |mount, _| {
        let light = train(mount, 1).create_group(layout::LIGHT_SOURCE).unwrap();
        put_array(&light, layout::VOLTS_TO_WATTS_ALGORITHM, &[3i32]);
        put_text(&light, layout::VOLTS_TO_WATTS_PARAMS, "1, 2");
        put_array(&light, layout::LIGHT_WAVELENGTH, &[1064.0f32]);
    });
    let parameters = parameters_of(&build, 1);
    // no equation, and the field says why, in the snapshot and on the laser; the rest of the light source is read
    assert!(parameters.light_source.volts_to_watts.is_none());
    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    for origin in [
        parameters.origins.get("light_source.volts_to_watts"),
        laser.origins.get("parameters.light_source.volts_to_watts"),
    ] {
        assert!(
            matches!(
                origin,
                Some(Origin::NotRead {
                    cause: NotReadCause::Fault,
                    ..
                })
            ),
            "{origin:?}"
        );
    }
    assert!(laser.origins.get("parameters").is_none());
    assert_eq!(
        quantity(&parameters, "light_source.wavelength").value,
        1064.0
    );
    // both attributes of the equation stay as the file has them
    let kept = parameters
        .extra
        .node(&["Light_Source".to_string()])
        .expect("the light source is kept");
    assert!(kept.attribute(layout::VOLTS_TO_WATTS_ALGORITHM).is_some());
    assert!(kept.attribute(layout::VOLTS_TO_WATTS_PARAMS).is_some());
    assert_eq!(
        validate_build(&build).count_of(FindingCode::NotRead),
        1,
        "{:?}",
        validate_build(&build)
    );
}

#[test]
fn a_fault_in_one_of_two_attributes_for_a_name_leaves_the_other_its_value_and_is_told_under_its_own_attribute(
) {
    let build = synthetic("params-name-held", |mount, _| {
        let scanner = train(mount, 1).create_group(layout::SCANNER).unwrap();
        let galvo = scanner.create_group(layout::GALVO_X).unwrap();
        put_text(&galvo, layout::TUNING_TYPE, "PID");
        put_array(&galvo, layout::GALVO_TUNING_TYPE, &[7i32]);
    });
    let parameters = parameters_of(&build, 1);
    // the attribute that is text holds the name, and the one that is not does not take it away
    assert_eq!(
        value(&parameters, "galvo_x.tuning_type"),
        ParameterValue::Text("PID".into())
    );
    assert!(parameters.origins.get("galvo_x.tuning_type").is_none());
    // the fault is told under the name of its own attribute, in the snapshot and on the laser
    let field = format!("galvo_x.tuning_type ({})", layout::GALVO_TUNING_TYPE);
    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    for origin in [
        parameters.origins.get(&field),
        laser.origins.get(&format!("parameters.{field}")),
    ] {
        assert!(
            matches!(
                origin,
                Some(Origin::NotRead {
                    cause: NotReadCause::Fault,
                    ..
                })
            ),
            "{origin:?}"
        );
    }
    // the attribute that was not read stays as the file has it; the one that was read is not kept twice
    let galvo = parameters
        .extra
        .node(&[layout::SCANNER.to_string(), layout::GALVO_X.to_string()])
        .expect("the galvo's remainder is kept");
    assert!(galvo.attribute(layout::GALVO_TUNING_TYPE).is_some());
    assert!(galvo.attribute(layout::TUNING_TYPE).is_none());
}

#[test]
fn two_attributes_for_one_name_that_both_cannot_be_read_are_two_faults_and_not_one() {
    // the tuning type has two names in the files, and here both are numbers where a text belongs: neither holds a value for the name
    let build = synthetic("params-name-both-unreadable", |mount, _| {
        let scanner = train(mount, 1).create_group(layout::SCANNER).unwrap();
        let galvo = scanner.create_group(layout::GALVO_X).unwrap();
        put_array(&galvo, layout::TUNING_TYPE, &[3i32]);
        put_array(&galvo, layout::GALVO_TUNING_TYPE, &[7i32]);
    });
    let parameters = parameters_of(&build, 1);
    assert!(parameters
        .values()
        .iter()
        .all(|(name, _)| name != "galvo_x.tuning_type"));
    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    // each fault is told under its own attribute's name, in the snapshot and on the laser: the second does not take the first's place
    let mut reasons = Vec::new();
    for attribute in [layout::TUNING_TYPE, layout::GALVO_TUNING_TYPE] {
        let field = format!("galvo_x.tuning_type ({attribute})");
        for origin in [
            parameters.origins.get(&field),
            laser.origins.get(&format!("parameters.{field}")),
        ] {
            match origin {
                Some(Origin::NotRead { cause, reason }) => {
                    assert_eq!(*cause, NotReadCause::Fault, "{field}");
                    assert!(reason.contains(attribute), "{field}: {reason}");
                    reasons.push(reason.clone());
                }
                other => panic!("{field}: expected a fault, got {other:?}"),
            }
        }
    }
    assert_ne!(
        reasons[0], reasons[2],
        "the two faults say different things"
    );
    // the report finds both, and both attributes stay as the file has them
    let report = validate_build(&build);
    assert_eq!(report.count_of(FindingCode::NotRead), 2, "{report:?}");
    let galvo = parameters
        .extra
        .node(&[layout::SCANNER.to_string(), layout::GALVO_X.to_string()])
        .expect("the galvo's remainder is kept");
    assert!(galvo.attribute(layout::TUNING_TYPE).is_some());
    assert!(galvo.attribute(layout::GALVO_TUNING_TYPE).is_some());
}

// ---------------------------------------------------------------- one attribute that cannot be read never costs a value other than its own

/// A valid value of the kind that a row needs.
enum Put {
    Float(f32),
    Whole(i32),
    Flag(u8),
    Text(&'static str),
}

/// One attribute of every kind of row, in every group that a train has: where it is below the train, its name, and a valid value. **Every kind of row is here**: text, a number with a unit,
/// a plain number, a whole number, a flag, a protocol, a period, and the equation's two attributes.
fn full_train() -> Vec<(Vec<&'static str>, &'static str, Put)> {
    vec![
        (vec![], layout::OPTICAL_TRAIN_ID, Put::Text("a train")),
        (vec![], layout::BEAM_WAIST_MAJOR, Put::Float(68.1)),
        (vec![], layout::BEAM_WAIST_MAJOR_UNIT, Put::Text("um")),
        (vec![], layout::M2_MAJOR, Put::Float(1.04)),
        (vec![], layout::OPTICAL_TRAIN_MOVEABLE, Put::Flag(1)),
        (
            vec![layout::SCANNER],
            layout::SCANNER_FIELD_SIZE_X,
            Put::Float(500.0),
        ),
        (vec![layout::SCANNER], layout::SCALING_X, Put::Float(1.0)),
        (
            vec![layout::SCANNER, layout::GALVO_X],
            layout::ACTUAL_BIT_RESOLUTION,
            Put::Whole(20),
        ),
        (
            vec![layout::SCANNER, layout::GALVO_X],
            layout::COMMUNICATION_PROTOCOL,
            Put::Text("SL2-100"),
        ),
        (
            vec![layout::SCANNER_CARD],
            layout::SAMPLE_PERIOD,
            Put::Float(10.0),
        ),
        (
            vec![layout::SCANNER_CARD],
            layout::ACTUAL_POSITION_TIMING_OFFSET,
            Put::Whole(0),
        ),
        (
            vec![layout::LIGHT_SOURCE],
            layout::LASER_MODEL,
            Put::Text("a laser"),
        ),
        (
            vec![layout::LIGHT_SOURCE],
            layout::LIGHT_WAVELENGTH,
            Put::Float(1064.0),
        ),
        (
            vec![layout::LIGHT_SOURCE],
            layout::LIGHT_WAVELENGTH_UNIT,
            Put::Text("nm"),
        ),
        (
            vec![layout::LIGHT_SOURCE],
            layout::VOLTS_TO_WATTS_ALGORITHM,
            Put::Text("POLYNOMIAL"),
        ),
        (
            vec![layout::LIGHT_SOURCE],
            layout::VOLTS_TO_WATTS_PARAMS,
            Put::Text("1, 2"),
        ),
    ]
}

/// Writes the optical train `number` with every attribute of [`full_train`] valid, except `broken`, which is the text given instead.
fn write_full_train(mount: &Group, number: u32, broken: Option<(&str, &str)>) {
    let train = train(mount, number);
    for (path, attribute, valid) in full_train() {
        let mut group = train.clone();
        for name in path {
            group = group
                .group(name)
                .or_else(|_| group.create_group(name))
                .unwrap();
        }
        match (broken, valid) {
            (Some((name, text)), _) if name == attribute => put_text(&group, attribute, text),
            (_, Put::Float(v)) => put_array(&group, attribute, &[v]),
            (_, Put::Whole(v)) => put_array(&group, attribute, &[v]),
            (_, Put::Flag(v)) => put_array(&group, attribute, &[v]),
            (_, Put::Text(t)) => put_text(&group, attribute, t),
        }
    }
}

/// Everything a snapshot says that can differ with one attribute: each value by its name, and the equation.
fn said(parameters: &LaserParameters) -> BTreeMap<String, String> {
    let mut said: BTreeMap<String, String> = parameters
        .values()
        .into_iter()
        .map(|(name, value)| (name, format!("{value:?}")))
        .collect();
    said.insert(
        "light_source.volts_to_watts".into(),
        format!("{:?}", parameters.light_source.volts_to_watts),
    );
    said
}

#[test]
fn one_attribute_that_cannot_be_read_never_costs_a_value_other_than_its_own() {
    let baseline = synthetic("params-full", |mount, _| {
        write_full_train(mount, 1, None);
        write_full_train(mount, 2, None);
    });
    let (base_one, base_two) = (parameters_of(&baseline, 1), parameters_of(&baseline, 2));
    assert!(
        baseline
            .laser(&LaserKey::new("Laser_1", 1))
            .unwrap()
            .origins
            .iter()
            .all(|(field, _)| !field.starts_with("parameters")),
        "the valid train has no fault"
    );
    let (mut without_a_value, mut changed_a_value) = (0, 0);
    for (path, attribute, _) in full_train() {
        for text in ["abc", ""] {
            let build = synthetic("params-break", |mount, _| {
                write_full_train(mount, 1, Some((attribute, text)));
                write_full_train(mount, 2, None);
            });
            let what = format!("{attribute} written as {text:?}");
            let broken = parameters_of(&build, 1);
            // the other laser is untouched
            assert_eq!(parameters_of(&build, 2), base_two, "{what}: laser 2");
            // at most the attribute's own field differs from the valid train
            let (before, after) = (said(&base_one), said(&broken));
            let changed: Vec<&String> = before
                .keys()
                .chain(after.keys())
                .filter(|name| before.get(*name) != after.get(*name))
                .collect();
            let mut distinct = changed.clone();
            distinct.sort();
            distinct.dedup();
            assert!(distinct.len() <= 1, "{what}: changed {distinct:?}");
            // a field that has no value now says why, and the attribute stays as the file has it
            let lost = distinct
                .iter()
                .filter(|name| before.contains_key(**name) && !after.contains_key(**name))
                .count();
            if lost == 1 {
                without_a_value += 1;
                assert_eq!(
                    broken.origins.iter().count(),
                    base_one.origins.iter().count() + 1,
                    "{what}: one origin tells why"
                );
                // which way it is told: an empty text is the writer's "no value" (not a fault, and the laser is told nothing); any other text is a fault, told on the laser too
                let field = distinct
                    .iter()
                    .find(|name| before.contains_key(**name) && !after.contains_key(**name))
                    .expect("one field lost its value");
                let told = broken.origins.get(field.as_str());
                let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
                let on_laser = laser.origins.get(&format!("parameters.{field}"));
                if text.is_empty() {
                    assert_eq!(told, Some(&Origin::placeholder_dropped("")), "{what}");
                    assert!(on_laser.is_none(), "{what}: not a fault");
                } else {
                    assert!(
                        matches!(
                            told,
                            Some(Origin::NotRead {
                                cause: NotReadCause::Fault,
                                ..
                            })
                        ),
                        "{what}: {told:?}"
                    );
                    assert_eq!(on_laser, told, "{what}: the laser is told the same");
                }
                let kept = if path.is_empty() {
                    broken.extra.attribute(attribute).is_some()
                } else {
                    let nodes: Vec<String> = path.iter().map(|s| s.to_string()).collect();
                    broken
                        .extra
                        .node(&nodes)
                        .is_some_and(|node| node.attribute(attribute).is_some())
                };
                assert!(kept, "{what}: the attribute is kept");
            } else if distinct.len() == 1 {
                changed_a_value += 1;
            }
        }
    }
    // the test checks something: some attributes lose their value (a number where a text is) and some only change it (a text where a text belongs)
    assert!(without_a_value >= 10, "{without_a_value}");
    assert!(changed_a_value >= 4, "{changed_a_value}");
}
