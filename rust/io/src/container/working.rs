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

//! The working file of a build that will be an archive.

use std::path::Path;

use build_log_archive::USERBLOCK;
use build_log_model::Error;
use hdf5::File;

use crate::hdf5::from_binding;
use crate::version::{check_libhdf5, libhdf5_version, Libhdf5Version, LIBHDF5_MINIMUM};

/// Creates the working file of a build whose version lives in an `.lbl` archive: an HDF5 file at `path`, **the final path of the archive**, with a userblock of [`USERBLOCK`] bytes in which the archive's headers will go when it is sealed.
/// The writer writes the build into the returned file, growing it as the build runs, and closes it (drops it) when the build is done; [`super::seal`] then makes the file an archive in place, with no copy.
///
/// The file is created **exclusively**: a path that exists is an error and nothing is overwritten. The libhdf5 minimum is checked first, as for any file.
pub fn create_working_file(path: impl AsRef<Path>) -> Result<File, Error> {
    create_working_file_with_minimum(path, LIBHDF5_MINIMUM)
}

/// [`create_working_file`] with the minimum given, so that a test can ask for one that the linked libhdf5 does not meet.
pub fn create_working_file_with_minimum(
    path: impl AsRef<Path>,
    minimum: Libhdf5Version,
) -> Result<File, Error> {
    check_libhdf5(libhdf5_version(), minimum)?;
    let mut builder = File::with_options();
    builder.create_plist().userblock(USERBLOCK);
    builder
        .create_excl(path.as_ref())
        .map_err(|e| from_binding("creating a working file", e))
}
